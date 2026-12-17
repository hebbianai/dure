//! Which Agents of this backend have an exact provider conversation as their
//! current one, so continuing it can keep the Agent that has it (#2385).
//! Answered from the store alone: no Host is asked, and nothing of the
//! conversation is returned. It is for the CLI and this computer's app; a
//! phone or a linked client can't call it.
use dure_app::{AgentRuntimeCloseStateV1, ProviderIdV1};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::{BackendDispatchError, ServiceState, valid_token};

/// Also the capability a backend that answers it declares.
pub(super) const OPERATION: &str = "agent_runtime.conversation.resolve.v1";
/// One Agent has a conversation, unless others were started on it before
/// continuing one kept its Agent. More than this are reported as incomplete.
const MAX_AGENTS: usize = 8;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BodyV1 {
    schema_version: u16,
    provider_id: ProviderIdV1,
    provider_conversation_ref: String,
}

/// Each Agent that has the conversation now and wasn't removed, with whether
/// its session was stopped. A session that exited by itself is not known here:
/// only its Host says so, and the caller asks it before acting.
pub(super) async fn resolve(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let invalid =
        || BackendDispatchError::terminal("agent_runtime_conversation_resolve_request_invalid");
    let body: BodyV1 = serde_json::from_value(body.clone()).map_err(|_| invalid())?;
    if body.schema_version != 1 || !valid_token(&body.provider_conversation_ref) {
        return Err(invalid());
    }
    let failed = || BackendDispatchError::from("agent_runtime_conversation_resolve_failed");
    let mut agents = Vec::new();
    for agent_id in state
        .store
        .agents_recorded_on_conversation(&body.provider_id, &body.provider_conversation_ref)
        .await
        .map_err(|_| failed())?
    {
        // An Agent that moved between its terminal and Chat keeps a record of
        // both; only the one it runs on now counts.
        let (conversation, ended) = match read_from(&state.store, &agent_id)
            .await
            .map_err(|_| failed())?
        {
            AgentRuntimeObservedV1::Stable { authority, .. } => (
                authority.provider_conversation_ref().map(str::to_owned),
                false,
            ),
            AgentRuntimeObservedV1::Closed { owner, .. } if !owner.admits_successor() => continue,
            AgentRuntimeObservedV1::Closed { close, .. } => (
                close
                    .intent
                    .source_authority
                    .provider_conversation_ref()
                    .map(str::to_owned),
                close.state == AgentRuntimeCloseStateV1::Stopped,
            ),
            AgentRuntimeObservedV1::Transitioning { transition, .. } => (
                transition
                    .intent
                    .provider_conversation_ref
                    .as_option()
                    .map(str::to_owned),
                false,
            ),
            // It has the conversation, though this backend can't restart it: the
            // caller says so instead of starting another Agent unasked.
            AgentRuntimeObservedV1::Unmanaged => {
                (Some(body.provider_conversation_ref.clone()), false)
            }
        };
        if conversation.as_deref() == Some(body.provider_conversation_ref.as_str()) {
            agents.push(json!({ "agentId": agent_id, "ended": ended }));
        }
    }
    let complete = agents.len() <= MAX_AGENTS;
    agents.truncate(MAX_AGENTS);
    Ok(json!({ "schemaVersion": 1, "agents": agents, "complete": complete }))
}
