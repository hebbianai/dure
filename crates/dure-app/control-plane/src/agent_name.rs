//! `agent_name.set` (#1978, `agent_name.v1`) renames an Agent. Anybody may,
//! but only a person changes a name a person gave. Who asks is what the
//! request says, as for the `dure send` header: this keeps agents from
//! undoing a person's choice by mistake, and is no security check. Who
//! manages an Agent grants nothing (`agent_manager`). Clients read the name
//! beside each Agent's manager (`agent_manager.links`), and its feed names the
//! Agent when that changed.
use std::collections::BTreeMap;

use dure_app::{
    AgentIdV1, AgentNameInputV1, AgentNamedByV1, AgentRenameV1, DomainStoreErrorV1, OperationIdV1,
};
use dure_app_sqlite::SqliteDomainStore;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::{BackendDispatchError, ServiceState, agent_spawn_parents};

pub(crate) const SET_OPERATION: &str = "agent_name.set";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    /// None takes the given name back. It has to be said.
    #[serde(deserialize_with = "Option::deserialize")]
    name: Option<String>,
    /// The agent that asks, as its environment claims it. None for a person.
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
    /// Who asks, as a client says it where this backend can't look its
    /// claim up: an agent on another computer. Nothing said is a person.
    #[serde(default)]
    by: Option<AgentNamedByV1>,
    /// A client kept it from before it knew the name here, or made it up. It
    /// counts only where nobody named the Agent.
    #[serde(default)]
    initial: bool,
}

/// Renames the Agent, and answers with what it is called now: its name as kept
/// (`AgentNameInputV1`), or what [`called`] says after one was taken back or
/// an initial one did not count: null for an Agent that is not registered yet.
pub(crate) async fn set(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    // Not the generic code: from that the app knows a backend too old for
    // `initial` or a null name (v0.3.28, `agentNameSync.ts`).
    let request_invalid = || BackendDispatchError::terminal("agent_manager_request_invalid");
    let body: SetBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != 1
        || body
            .caller
            .as_ref()
            .is_some_and(|caller| !caller.is_valid())
    {
        return Err(request_invalid());
    }
    let name = body
        .name
        .as_deref()
        .map(AgentNameInputV1::new)
        .transpose()
        .map_err(|_| request_invalid())?;
    // A Session no Agent is bound to is a person in a Dure terminal pane.
    let by_agent = body.by == Some(AgentNamedByV1::Agent)
        || match &body.caller {
            Some(caller) => caller.agent(state).await.is_some(),
            None => false,
        };
    let by = if by_agent {
        AgentNamedByV1::Agent
    } else {
        AgentNamedByV1::Person
    };
    let renamed = state
        .store
        .rename_agent(&body.agent_id, name.as_ref(), by, body.initial)
        .await;
    match renamed {
        Ok(AgentRenameV1::Renamed { changed }) => {
            if changed {
                state.agent_manager_changes.announce(&body.agent_id);
            }
            let name = match name {
                Some(name) => Some(name.as_str().to_owned()),
                None => called_now(&state.store, &body.agent_id).await?,
            };
            Ok(json!({ "schemaVersion": 1, "name": name, "changed": changed }))
        }
        Ok(AgentRenameV1::Named) => {
            let name = called_now(&state.store, &body.agent_id).await?;
            Ok(json!({ "schemaVersion": 1, "name": name, "changed": false }))
        }
        Ok(AgentRenameV1::NamedByPerson) => {
            Err(BackendDispatchError::terminal("agent_name_named_by_person"))
        }
        Err(DomainStoreErrorV1::NotFound { .. }) => {
            Err(BackendDispatchError::terminal("agent_name_agent_not_found"))
        }
        Err(_) => Err(BackendDispatchError::from("agent_name_store_failed")),
    }
}

/// What the Agent is called now.
pub(crate) async fn called_now(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<Option<String>, BackendDispatchError> {
    let failed = || BackendDispatchError::from("agent_name_store_failed");
    let run = agent_spawn_parents::run_parents(store, [agent_id.clone()])
        .await
        .map_err(|_| failed())?;
    let mut called = called(store, std::slice::from_ref(agent_id), run.names)
        .await
        .map_err(|_| failed())?;
    Ok(called.remove(agent_id).flatten())
}

/// What each of these Agents this backend knows is called: the name somebody
/// gave it, else the one in `run_names`, which its Run was given at its start.
/// None for one nobody named.
pub(crate) async fn called(
    store: &SqliteDomainStore,
    agent_ids: &[AgentIdV1],
    mut run_names: BTreeMap<AgentIdV1, String>,
) -> Result<BTreeMap<AgentIdV1, Option<String>>, DomainStoreErrorV1> {
    let given = store.given_agent_names(agent_ids).await?;
    Ok(given
        .into_iter()
        .map(|(agent_id, given)| {
            let name = given.or_else(|| run_names.remove(&agent_id));
            (agent_id, name)
        })
        .collect())
}

/// The schedule that began each of these Runs, by its Agent. The recorded
/// operation, never the made-up name, identifies it.
pub(crate) async fn schedules(
    store: &SqliteDomainStore,
    scheduled: Vec<(AgentIdV1, OperationIdV1)>,
) -> Result<BTreeMap<AgentIdV1, String>, DomainStoreErrorV1> {
    let operations: Vec<_> = scheduled.iter().map(|(_, run)| run.clone()).collect();
    let mut names = store.schedule_run_names(&operations).await?;
    Ok(scheduled
        .into_iter()
        .filter_map(|(agent_id, run)| Some((agent_id, names.remove(run.as_str())?)))
        .collect())
}

/// Adds `givenName` to the Run entries whose Agent is called something other
/// than its handle. A store that can't say now leaves them as they were: the
/// name only labels a Run.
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
        .filter_map(|(agent_id, name)| Some((agent_id.as_str().to_owned(), name?)))
        .collect();
    for run in &mut *runs {
        if let Some(name) = run["agentId"].as_str().and_then(|id| given.get(id))
            && run["name"] != json!(name)
        {
            run["givenName"] = json!(name);
        }
    }
    // The generated prefix only narrows the query. The recorded spawn
    // operation, never the folder or its hash, identifies the schedule.
    let operations: Vec<_> = runs
        .iter()
        .filter(|run| run["agentNameSupplied"] == false)
        .filter_map(|run| {
            run["name"].as_str()?.strip_prefix("scheduled-")?;
            OperationIdV1::new(run["operationId"].as_str()?).ok()
        })
        .collect();
    let Ok(names) = store.schedule_run_names(&operations).await else {
        return;
    };
    for run in runs {
        if let Some(name) = run["operationId"].as_str().and_then(|id| names.get(id)) {
            run["scheduleName"] = json!(name);
        }
    }
}

/// Splits a `project/name` reference into `(normalized_project_key, local_name)`.
pub(crate) fn split_project_agent_name(reference: &str) -> Option<(String, &str)> {
    reference.rsplit_once('/').and_then(|(project, local)| {
        let (project_key, local_key) = (
            dure_app::agent_name_key(project),
            dure_app::agent_name_key(local),
        );
        (!project_key.is_empty() && !local_key.is_empty()).then_some((project_key, local))
    })
}

/// Filters candidate `agent_ids` to those whose recorded project display name
/// matches `project_key`, stopping early once `limit` matches are collected.
pub(crate) async fn agents_in_project(
    store: &SqliteDomainStore,
    agent_ids: &[AgentIdV1],
    project_key: &str,
    limit: Option<usize>,
) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
    let mut matched = Vec::new();
    for chunk in agent_ids.chunks(500) {
        let origins = store.agent_origins(chunk).await?;
        for origin in origins {
            if origin
                .project_name
                .as_deref()
                .is_some_and(|display| dure_app::agent_name_key(display) == project_key)
            {
                matched.push(origin.agent_id);
                if limit.is_some_and(|cap| matched.len() >= cap) {
                    return Ok(matched);
                }
            }
        }
    }
    Ok(matched)
}
