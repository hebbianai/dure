//! `agent_name.set` (#1978, `agent_name.v1`) renames an Agent. A person may
//! rename any Agent; an agent, itself and the Agents under it, and never a
//! name a person gave. Who asks is what the request says, as for the
//! `dure send` header: this keeps agents from undoing a person's choice by
//! mistake, and is no security check.
use std::collections::BTreeMap;

use dure_app::{AgentIdV1, AgentNameInputV1, AgentNamedByV1, AgentRenameV1, DomainStoreErrorV1};
use dure_app_sqlite::SqliteDomainStore;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_manager;
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::{BackendDispatchError, ServiceState};

pub(crate) const SET_OPERATION: &str = "agent_name.set";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    name: String,
    /// The agent that asks, as its environment claims it. None for a person.
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

/// Renames the Agent, and answers with its name as kept.
pub(crate) async fn set(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let request_invalid = || BackendDispatchError::terminal("agent_name_request_invalid");
    let body: SetBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != 1
        || body
            .caller
            .as_ref()
            .is_some_and(|caller| !caller.is_valid())
    {
        return Err(request_invalid());
    }
    let name = AgentNameInputV1::new(&body.name)
        .map_err(|_| BackendDispatchError::terminal("agent_name_invalid"))?;
    // A Session no Agent is bound to is a person in a Dure terminal pane.
    let by = match &body.caller {
        Some(caller) => match caller.agent(state).await {
            Some(caller) => {
                if caller != body.agent_id
                    && !agent_manager::is_under(&state.store, &body.agent_id, &caller).await?
                {
                    return Err(BackendDispatchError::terminal(
                        "agent_name_not_under_caller",
                    ));
                }
                AgentNamedByV1::Agent
            }
            None => AgentNamedByV1::Person,
        },
        None => AgentNamedByV1::Person,
    };
    match state.store.rename_agent(&body.agent_id, &name, by).await {
        Ok(AgentRenameV1::Renamed { changed }) => {
            Ok(json!({ "schemaVersion": 1, "name": name.as_str(), "changed": changed }))
        }
        Ok(AgentRenameV1::NamedByPerson) => {
            Err(BackendDispatchError::terminal("agent_name_named_by_person"))
        }
        Err(DomainStoreErrorV1::NotFound { .. }) => {
            Err(BackendDispatchError::terminal("agent_name_agent_not_found"))
        }
        Err(_) => Err(BackendDispatchError::from("agent_name_unavailable")),
    }
}

/// Adds `givenName` to the Run entries whose Agent somebody renamed. A store
/// that can't say now leaves them as they were: the name only labels a Run.
pub(crate) async fn attach_to_runs(store: &SqliteDomainStore, runs: &mut [Value]) {
    let agent_ids: Vec<AgentIdV1> = runs
        .iter()
        .filter_map(|run| run["agentId"].as_str())
        .filter_map(|id| AgentIdV1::new(id).ok())
        .collect();
    let Ok(given) = store.given_agent_names(&agent_ids).await else {
        return;
    };
    let given: BTreeMap<String, String> = given
        .into_iter()
        .map(|(agent_id, name)| (agent_id.as_str().to_owned(), name))
        .collect();
    for run in runs {
        if let Some(name) = run["agentId"].as_str().and_then(|id| given.get(id)) {
            run["givenName"] = json!(name);
        }
    }
}
