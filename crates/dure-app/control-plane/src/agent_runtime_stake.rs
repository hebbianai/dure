//! What removing an Agent would lose (#2424): how many Agents it manages, its
//! goal and its unread Messages. From the store alone, so it answers for a
//! running and for an ended Agent. Counts and a status only, for the CLI and
//! this computer's app; a phone or a linked client can't call it. Reading it
//! and then acting is not one step: it guards against a mistake, not a race.
use std::collections::BTreeSet;

use dure_app::{AgentGoalStore, AgentIdV1, DomainStore};
use dure_app_sqlite::AgentSpawnListing;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_manager::manager_of;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::agent_spawn_api::run_page;
use crate::{BackendDispatchError, ServiceState};

/// Also the capability a backend that answers it declares.
pub(super) const OPERATION: &str = "agent_runtime.stake.inspect.v1";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
}

fn failed<E>(_error: E) -> BackendDispatchError {
    BackendDispatchError::from("agent_runtime_stake_inspect_failed")
}

pub(super) async fn inspect(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let invalid = || BackendDispatchError::terminal("agent_runtime_stake_inspect_request_invalid");
    let BodyV1 {
        schema_version,
        agent_id,
    } = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if schema_version != 1 {
        return Err(invalid());
    }
    state
        .store
        .agent(&agent_id)
        .await
        .map_err(failed)?
        .ok_or_else(|| BackendDispatchError::terminal("agent_runtime_stake_agent_not_found"))?;
    let goal = state.store.agent_goal(&agent_id).await.map_err(failed)?;
    let unread_messages = state
        .store
        .unread_agent_messages(&agent_id)
        .await
        .map_err(failed)?;
    Ok(json!({
        "schemaVersion": 1,
        "manages": manages(state, &agent_id).await?,
        "goal": goal.map(|goal| goal.status),
        "unreadMessages": unread_messages,
    }))
}

/// How many Agents it manages now, by the rule the Work view follows
/// ([`manager_of`]), without those that are gone. A worker whose brief waits
/// behind a first-run question counts: its launch is not finished, but it runs.
async fn manages(state: &ServiceState, manager: &AgentIdV1) -> Result<usize, BackendDispatchError> {
    let mut candidates: BTreeSet<AgentIdV1> = state
        .store
        .agents_put_under(manager)
        .await
        .map_err(failed)?
        .into_iter()
        .collect();
    let mut after = None;
    loop {
        let (receipts, next) = run_page(
            &state.store,
            after.as_ref(),
            AgentSpawnListing::ChildrenOfAgent(manager),
        )
        .await?;
        candidates.extend(receipts.into_iter().map(|receipt| receipt.plan.agent_id));
        after = next;
        if after.is_none() {
            break;
        }
    }
    let mut managed = 0;
    for agent_id in candidates {
        if manager_of(&state.store, &agent_id).await?.as_ref() == Some(manager)
            && !gone(state, &agent_id).await?
        {
            managed += 1;
        }
    }
    Ok(managed)
}

/// Whether the Agent was removed or never got a runtime, as a launch that
/// failed first leaves it.
async fn gone(state: &ServiceState, agent_id: &AgentIdV1) -> Result<bool, BackendDispatchError> {
    Ok(
        match read_from(&state.store, agent_id).await.map_err(failed)? {
            AgentRuntimeObservedV1::Unmanaged => true,
            AgentRuntimeObservedV1::Closed { owner, .. } => !owner.admits_successor(),
            AgentRuntimeObservedV1::Stable { .. }
            | AgentRuntimeObservedV1::Transitioning { .. } => false,
        },
    )
}
