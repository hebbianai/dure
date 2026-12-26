//! Which Agents stay awake however long they are idle (#3928). A person or
//! another Agent sets it for one Agent; the backend that runs the Agent holds
//! it, and every idle rule reads it (`idle::lock_restable_source` and
//! `idle::rest`), as does the cleanup of ephemeral Agents.
//!
//! - `agent_runtime.keep_awake.get` says whether it is set for one Agent.
//! - `agent_runtime.keep_awake.set` sets it. It starts nothing: an Agent that
//!   rests already, or whose rest is under way, still wakes for a message or
//!   a person.
//!
//! Both are gated by the one `agent_runtime.keep_awake.v1` capability.
use super::*;

pub(crate) const GET_OPERATION: &str = "agent_runtime.keep_awake.get";
pub(crate) const SET_OPERATION: &str = "agent_runtime.keep_awake.set";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GetBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    keep_awake: bool,
}

fn request_invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_runtime_hibernate_request_invalid")
}

fn unavailable() -> BackendDispatchError {
    BackendDispatchError::from("agent_runtime_store_failed")
}

fn answer(agent_id: &AgentIdV1, keep_awake: bool) -> serde_json::Value {
    json!({ "schemaVersion": 1, "agentId": agent_id, "keepAwake": keep_awake })
}

pub(crate) async fn get(
    state: &ServiceState,
    body: &serde_json::Value,
) -> Result<serde_json::Value, BackendDispatchError> {
    let body: GetBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != 1 {
        return Err(request_invalid());
    }
    let kept = state
        .store
        .agent_kept_awake(&body.agent_id)
        .await
        .map_err(|_| unavailable())?;
    Ok(answer(&body.agent_id, kept))
}

pub(crate) async fn set(
    state: &ServiceState,
    body: &serde_json::Value,
) -> Result<serde_json::Value, BackendDispatchError> {
    let body: SetBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != 1 {
        return Err(request_invalid());
    }
    state
        .store
        .keep_agent_awake(&body.agent_id, body.keep_awake)
        .await
        .map_err(|error| match error {
            dure_app::DomainStoreErrorV1::NotFound { .. } => {
                BackendDispatchError::terminal("agent_keep_awake_agent_not_found")
            }
            _ => unavailable(),
        })?;
    Ok(answer(&body.agent_id, body.keep_awake))
}
