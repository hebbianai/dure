//! `client_link.introduce` (#1799, slice 3c): an agent of this computer
//! that starts a Run on the backend a profile reaches is introduced to it,
//! so that a consent of the `introduced` scope lets that backend's agents
//! message it. This computer's CLI records it as it starts the Run; the
//! remote can't. The answer names this computer as the remote backends
//! know it, which the Run records as its parent.

use dure_app::{AgentIdV1, ClientLinkIntroductionV1, DomainStore};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{WIRE, link::this_client, profile_now};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::capability_wire::clock;
use crate::{BackendDispatchError, ServiceState};

pub(crate) const INTRODUCE: &str = "client_link.introduce";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct IntroduceBodyV1 {
    schema_version: u16,
    profile_id: String,
    /// The agent the calling process runs as.
    agent: CallerAgentClaimV1,
}

pub(super) async fn introduce(
    state: &ServiceState,
    body: IntroduceBodyV1,
) -> Result<Value, BackendDispatchError> {
    WIRE.schema(body.schema_version)?;
    // A profile of this computer's that reaches a remote backend over SSH,
    // and the backend it expects there: a profile pointed at another
    // backend later doesn't carry the introduction.
    let (destination, _) = profile_now(state, &body.profile_id)?;
    let agent_id = agent(state, &body.agent).await?;
    let client = this_client(state)
        .await
        .map_err(|_| BackendDispatchError::from("client_link_store_failed"))?;
    state
        .store
        .introduce_client_link_agent(&ClientLinkIntroductionV1 {
            profile_id: body.profile_id,
            backend_id: destination.backend_id,
            agent_id: agent_id.clone(),
            introduced_at_ms: clock()?,
        })
        .await
        .map_err(|error| WIRE.store_error(error))?;
    Ok(json!({
        "schemaVersion": dure_app::CLIENT_LINK_SCHEMA_VERSION_V1,
        "clientId": client.client_id,
        "agentId": agent_id,
    }))
}

/// The agent the claim names, when this backend has it.
async fn agent(
    state: &ServiceState,
    claim: &CallerAgentClaimV1,
) -> Result<AgentIdV1, BackendDispatchError> {
    let unknown = || {
        BackendDispatchError::terminal("client_link_agent_unknown")
            .with_message("only an agent of this computer can be introduced to a backend")
    };
    let agent_id = claim.agent(state).await.ok_or_else(unknown)?;
    state
        .store
        .agent(&agent_id)
        .await
        .map_err(|error| WIRE.store_error(error))?
        .ok_or_else(unknown)?;
    Ok(agent_id)
}
