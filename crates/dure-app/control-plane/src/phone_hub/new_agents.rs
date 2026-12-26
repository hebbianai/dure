//! The paired phone adapts New to the same Run owner as desktop and CLI.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use super::chats::BackendChats;
use crate::agent_start;
use crate::{BackendDispatchError, BackendRequestAuthority, ServiceState};
use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentSpawnJournalReceiptV1, AgentSpawnRecoveryDirectiveV1,
    AgentSpawnStageV1, DomainStore, ProviderCredentialProfileStore, ProviderIdV1,
    ProviderLaunchPermissionOverrideV1,
};
use dure_hub_protocol::HubCatalog;
use dure_hub_protocol::agent_spawn::{
    Ask, CAPABILITY, FailedStart, Failure, MAX_ANSWER_BYTES, MAX_CHOICES, StartStage,
};
use dure_phone_hub::agent_spawn::AgentSpawnBackend;
use dure_phone_hub::permission::{Asks, ENDED};
use serde_json::{Value, json};

pub(super) struct NewAgents {
    phones: Arc<BackendChats>,
}
impl NewAgents {
    pub(super) fn new(phones: Arc<BackendChats>) -> Self {
        Self { phones }
    }
}
impl AgentSpawnBackend for NewAgents {
    fn offered(&self) -> bool {
        self.phones.backend().is_ok()
            && crate::control_plane_capabilities()
                .iter()
                .any(|cap| cap == CAPABILITY)
    }
    fn failed_starts(&self, within: Duration) -> Vec<FailedStart> {
        let Ok(state) = self.phones.backend() else {
            return Vec::new();
        };
        self.phones
            .wait(within, failed_starts(&state))
            .unwrap_or_default()
    }

    fn request(
        &self,
        ask: Ask,
        mut body: Value,
        catalog: Option<HubCatalog>,
        within: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, Failure> {
        let permission = asks.permission();
        let operation = match ask {
            Ask::Start => "agent_spawn.start",
            Ask::Status => "agent_spawn.status",
            Ask::Offer => "projects.list",
        };
        self.phones
            .run_full(operation, within, asks, |state| async move {
                if !crate::control_plane_capabilities()
                    .iter()
                    .any(|cap| cap == CAPABILITY)
                {
                    return Err(BackendDispatchError::terminal(
                        "backend_expectation_mismatch",
                    ));
                }
                if permission
                    .as_ref()
                    .is_some_and(|permission| !permission.holds())
                {
                    return Err(
                        BackendDispatchError::terminal("phone_not_paired").with_message(ENDED)
                    );
                }
                match ask {
                    Ask::Start => {
                        // Construct the backend claim here. A phone supplies only
                        // the selected identity, never a session or bearer material.
                        if let Some(id) =
                            body.pointer("/parentClaim/agentId").and_then(Value::as_str)
                        {
                            let id = AgentIdV1::new(id).map_err(|_| {
                                BackendDispatchError::terminal("agent_spawn_request_invalid")
                            })?;
                            if state
                                .store
                                .agent(&id)
                                .await
                                .map_err(|error| BackendDispatchError::from(error.to_string()))?
                                .is_none()
                            {
                                return Err(BackendDispatchError::terminal(
                                    "agent_spawn_request_invalid",
                                ));
                            }
                            body["parentClaim"] = json!({ "agentId": id });
                        }
                        // No hub state lock is held across the Run. Its personal
                        // store can acquire the hub's workspace in the usual way.
                        let authority = BackendRequestAuthority {
                            backend_id: state.descriptor.backend_id.clone(),
                            generation: state.descriptor.generation.clone(),
                        };
                        if permission
                            .as_ref()
                            .is_some_and(|permission| !permission.holds())
                        {
                            return Err(BackendDispatchError::terminal("phone_not_paired")
                                .with_message(ENDED));
                        }
                        agent_start::start(&state, &authority, agent_start::Source::Phone, &body)
                            .await
                    }
                    Ask::Status => {
                        let body = serde_json::from_value(body).map_err(|_| {
                            BackendDispatchError::terminal("agent_spawn_status_request_invalid")
                        })?;
                        crate::show_agent_spawn(&state, body)
                            .await
                            .map_err(BackendDispatchError::from)
                    }
                    Ask::Offer => offer(&state, body, catalog).await,
                }
            })
            .map_err(|error| Failure {
                code: error.code,
                message: error.message,
                details: error.details,
                disposition: serde_json::to_value(error.disposition)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "retry_same".into()),
            })
    }
}

/// An explicit failure before the runtime was recorded. A slow launch,
/// folder question, failed delivery or later resume is not a failed start.
pub(super) fn failed_stage(run: &AgentSpawnJournalReceiptV1) -> Option<StartStage> {
    use AgentSpawnStageV1 as Stage;
    if crate::folder_questions::waits(run) {
        return None;
    }
    let AgentSpawnRecoveryDirectiveV1::RetryRequired { stage, .. } = &run.recovery else {
        return None;
    };
    match stage {
        Stage::Worktree => Some(StartStage::Worktree),
        Stage::RuntimeLaunch => Some(StartStage::RuntimeLaunch),
        Stage::StructuredLaunch => Some(StartStage::StructuredLaunch),
        _ => None,
    }
}

async fn failed_starts(state: &ServiceState) -> Vec<FailedStart> {
    let mut rows = Vec::new();
    let mut after = None;
    let mut projects = None;
    while let Ok((runs, next)) = crate::agent_spawn_api::run_page(
        &state.store,
        after.as_ref(),
        dure_app_sqlite::AgentSpawnListing::FailedStarts,
    )
    .await
    {
        if !runs.is_empty() && projects.is_none() {
            projects = crate::projects_catalog(state).await.ok();
        }
        for run in runs {
            let Some(stage) = failed_stage(&run) else {
                continue;
            };
            if run.plan.authority.backend_id != state.descriptor.backend_id
                || !(1..=8_640_000_000_000_000).contains(&run.updated_at_ms)
            {
                continue;
            }
            let request = &run.plan.request;
            let project_name = projects
                .as_ref()
                .and_then(|catalog| catalog.project(request.project_id.as_str()))
                .map(|project| project.projection().display_name.clone());
            rows.push(FailedStart {
                agent_id: run.plan.agent_id.to_string(),
                name: request.agent_name.clone(),
                provider_id: request.provider_id.as_str().to_owned(),
                project_name,
                start_failed_at_ms: run.updated_at_ms as u64,
                stage,
                reason: run
                    .failure_code()
                    .and_then(|code| serde_json::from_value(json!(code)).ok()),
            });
        }
        if next.is_none() {
            break;
        }
        after = next;
    }
    rows
}

async fn offer(
    state: &ServiceState,
    body: Value,
    catalog: Option<HubCatalog>,
) -> Result<Value, BackendDispatchError> {
    let projects = crate::projects_catalog(state).await?;
    let mut result = json!({
        "schemaVersion": 1, "projects": [], "agents": [], "providers": [], "accounts": [],
        "models": [], "efforts": [], "permissions": ["require_approvals", "auto_edit", "bypass_approvals"],
        "defaults": {}, "truncated": false,
    });
    let listed: Vec<_> = projects
        .projects()
        .take(MAX_CHOICES + 1)
        .map(|project| {
            json!({
                "projectId": project.projection().id, "name": project.projection().display_name,
                "pathHint": project.root().to_string_lossy(),
            })
        })
        .collect();
    result["projects"] = json!(listed);
    result["providers"] = json!(
        dure_provider_adapter::reviewed_native_provider_ids()
            .map(|provider| json!({
                "providerId": provider, "label": provider,
            }))
            .collect::<Vec<_>>()
    );
    if let Some(catalog) = catalog {
        let (agents, incomplete) = agents(state, &catalog).await?;
        result["agents"] = agents;
        result["truncated"] = json!(incomplete);
    }
    // Without a provider selection these defaults are inherited, as in Run.
    // No desktop frontend preferences or alternate defaults are consulted.
    if let Some(provider) = body["providerId"].as_str() {
        let provider = ProviderIdV1::new(provider)
            .map_err(|_| BackendDispatchError::terminal("agent_spawn_request_invalid"))?;
        let defaults = state
            .store
            .provider_launch_defaults()
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        result["defaults"]["permissionOverride"] =
            json!(ProviderLaunchPermissionOverrideV1::from_concrete(
                &defaults.resolve_permission_mode(&provider, None)
            ));
        let registered = state
            .store
            .provider_credential_profiles(&provider)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        let names = state
            .store
            .provider_account_names(&provider)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        let mut accounts = vec![
            json!({"label": "Provider default", "executionProfile": {"kind": "provider_default"}}),
        ];
        let mut seen_accounts = BTreeSet::new();
        for profile in registered.iter().take(MAX_CHOICES) {
            if !seen_accounts.insert(&profile.credential_generation) {
                continue;
            }
            let label = names
                .iter()
                .find(|name| name.credential_generation == profile.credential_generation)
                .map_or(profile.reference_id.as_str(), |name| name.name.as_str());
            let execution = AgentExecutionProfileV1::CredentialReference {
                reference_id: profile.reference_id.clone(),
                credential_generation: None,
            };
            let observed = state
                .credential_profiles
                .observe_profile_login(&provider, &execution, crate::now_ms().unwrap_or_default())
                .await;
            let usage = observed
                .as_ref()
                .and_then(|login| login.limit_reading())
                .and_then(|(used, _)| used);
            let availability = if observed
                .as_ref()
                .is_some_and(|login| login.signed_in == Some(false))
            {
                "signed_out"
            } else if usage.is_some_and(|used| used >= 100.0) {
                "limit_reached"
            } else {
                "unknown"
            };
            accounts.push(json!({"label": label, "executionProfile": {"kind":"credential_reference", "reference_id":profile.reference_id},
                "availability": availability, "usage":usage.map(|used|format!("{used:.0}%"))}));
        }
        result["accounts"] = json!(accounts);
        if registered.len() > MAX_CHOICES {
            result["truncated"] = json!(true);
        }
        let mut request = json!({"schemaVersion":1,"providerId":provider});
        if let Some(reference) = body
            .pointer("/executionProfile/reference_id")
            .and_then(Value::as_str)
        {
            let profile = state
                .store
                .provider_credential_profile(&provider, reference)
                .await
                .map_err(|error| BackendDispatchError::from(error.to_string()))?
                .ok_or_else(|| {
                    BackendDispatchError::terminal("provider_credential_profile_unavailable")
                })?;
            // This locator stays inside the backend. The phone sees only the
            // registered reference and the public model projection below.
            request["credentialProfile"] = json!({"referenceId":reference,"profileDirectoryName":profile.profile_directory_name.as_str()});
        }
        {
            let catalog =
                crate::provider_model_catalog::read(request, &state.structured_runtimes).await?;
            let mut efforts = BTreeSet::new();
            let mut models = Vec::new();
            for model in catalog["models"]
                .as_array()
                .into_iter()
                .flatten()
                .take(MAX_CHOICES + 1)
            {
                if let Some(id) = model["value"].as_str() {
                    models
                        .push(json!({"id":id,"label":model["displayName"].as_str().unwrap_or(id)}));
                }
                for effort in model["supportedEffortLevels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    efforts.insert(effort.to_owned());
                }
            }
            result["models"] = json!(models);
            result["efforts"] = json!(efforts);
        }
    }
    bound_offer(&mut result);
    Ok(result)
}

/// Work's existing catalog supplies current rows. Relations still come from
/// the backend's manager owner; an unreachable box is never treated as ended.
async fn agents(
    state: &ServiceState,
    catalog: &HubCatalog,
) -> Result<(Value, bool), BackendDispatchError> {
    let mut incomplete = catalog
        .unreachable
        .iter()
        .any(|row| row.box_id == super::THIS_BOX_ID);
    let mut identities = BTreeMap::new();
    for row in catalog
        .sessions
        .iter()
        .filter(|row| row.box_id == super::THIS_BOX_ID)
    {
        let id = match row
            .presentation
            .as_ref()
            .and_then(|shown| shown.agent_id.as_deref())
        {
            Some(id) => AgentIdV1::new(id).ok(),
            None => {
                crate::agent_runtime_session_lookup::session_agent(
                    state,
                    &row.session_id,
                    &row.workspace_id,
                )
                .await
            }
        };
        if let Some(id) = id {
            identities.insert(
                id,
                (
                    row.presentation
                        .as_ref()
                        .and_then(|shown| shown.project_id.clone()),
                    !matches!(row.lifecycle.as_str(), "ended" | "exited"),
                ),
            );
        }
        if identities.len() > MAX_CHOICES {
            incomplete = true;
            break;
        }
    }
    for row in catalog
        .chat_sessions
        .iter()
        .filter(|row| row.box_id == super::THIS_BOX_ID && row.runs_on.is_none())
    {
        if identities.len() > MAX_CHOICES {
            incomplete = true;
            break;
        }
        if let Ok(id) = AgentIdV1::new(&row.agent_id) {
            identities.insert(
                id,
                (
                    row.presentation
                        .as_ref()
                        .and_then(|shown| shown.project_id.clone()),
                    true,
                ),
            );
        }
    }
    let mut leads = BTreeSet::new();
    for id in identities.keys() {
        if let Some(manager) = crate::agent_manager::manager_of(&state.store, id).await? {
            leads.insert(manager);
        }
    }
    let mut agents = Vec::new();
    for (id, (project, current)) in identities.into_iter().take(MAX_CHOICES + 1) {
        if let Some(agent) = state
            .store
            .agent(&id)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?
        {
            let project = match project {
                Some(project) => Some(project),
                None => state
                    .store
                    .workspace(&agent.workspace_id)
                    .await
                    .map_err(|error| BackendDispatchError::from(error.to_string()))?
                    .map(|workspace| workspace.project_id.to_string()),
            };
            let name = state.phone_hub.agent_name(&state.store, agent).await;
            agents.push(json!({"agentId":id,"name":name,"projectId":project,"current":current,"leads":leads.contains(&id)}));
        }
    }
    Ok((json!(agents), incomplete))
}

/// Count bounds and an encoded-byte bound both apply. No identifier is cut.
fn bound_offer(offer: &mut Value) {
    const LISTS: [&str; 7] = [
        "projects",
        "agents",
        "providers",
        "accounts",
        "models",
        "efforts",
        "permissions",
    ];
    for key in LISTS {
        if let Some(list) = offer[key].as_array_mut() {
            if list.len() > MAX_CHOICES {
                list.truncate(MAX_CHOICES);
                offer["truncated"] = json!(true);
            }
        }
    }
    while serde_json::to_vec(offer).map_or(usize::MAX, |bytes| bytes.len())
        > MAX_ANSWER_BYTES - 1024
    {
        let key = LISTS
            .iter()
            .filter(|key| offer[**key].as_array().is_some_and(|list| !list.is_empty()))
            .max_by_key(|key| serde_json::to_vec(&offer[**key]).map_or(0, |bytes| bytes.len()));
        let Some(key) = key else {
            break;
        };
        offer[*key].as_array_mut().expect("list selected").pop();
        offer["truncated"] = json!(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_choice_lists_are_bounded_and_report_the_omission() {
        let mut offer = json!({"schemaVersion":1,"truncated":false,
            "agents":(0..MAX_CHOICES + 2).map(|id| json!({"agentId":format!("agent-{id}"),"name":"x".repeat(8192)})).collect::<Vec<_>>(),
            "models":(0..MAX_CHOICES + 2).map(|id| json!({"id":format!("model-{id}")})).collect::<Vec<_>>()});
        bound_offer(&mut offer);
        assert_eq!(offer["truncated"], true);
        assert!(offer["agents"].as_array().unwrap().len() <= MAX_CHOICES);
        assert!(offer["models"].as_array().unwrap().len() <= MAX_CHOICES);
        assert!(serde_json::to_vec(&offer).unwrap().len() <= MAX_ANSWER_BYTES - 1024);
        assert_eq!(offer["agents"][0]["agentId"], "agent-0");
    }
}
