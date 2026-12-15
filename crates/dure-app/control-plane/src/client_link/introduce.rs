//! `client_link.introduce` (#1799, slice 3c): an agent of this computer
//! that started a Run on the backend a profile reaches is introduced to it,
//! so that a consent of the `introduced` scope lets that backend's agents
//! message it. This computer's CLI records it once that backend started the
//! Run; the remote can't. With the Run's operation and child, the Run is
//! recorded too (slice 4): only its child's results are accepted from that
//! backend, and only for it. `client_link.client` names this computer as the
//! remote backends know it, and the calling agent, which the Run records as
//! its parent, and records nothing.

use dure_app::{AgentIdV1, ClientLinkIntroductionV1, ClientLinkRunV1, DomainStore, OperationIdV1};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{WIRE, link::this_client, profile_now};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::capability_wire::clock;
use crate::{BackendDispatchError, ServiceState};

pub(crate) const INTRODUCE: &str = "client_link.introduce";
pub(crate) const CLIENT: &str = "client_link.client";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ClientBodyV1 {
    schema_version: u16,
    /// The agent the calling process runs as.
    agent: CallerAgentClaimV1,
}

/// This computer as the remote backends know it, and the agent the calling
/// process runs as. Nothing is recorded.
pub(super) async fn client(
    state: &ServiceState,
    body: ClientBodyV1,
) -> Result<Value, BackendDispatchError> {
    WIRE.schema(body.schema_version)?;
    let agent_id = agent(state, &body.agent).await?;
    let client = this_client(state)
        .await
        .map_err(|_| BackendDispatchError::from("client_link_store_failed"))?;
    Ok(json!({
        "schemaVersion": dure_app::CLIENT_LINK_SCHEMA_VERSION_V1,
        "clientId": client.client_id,
        "agentId": agent_id,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct IntroduceBodyV1 {
    schema_version: u16,
    profile_id: String,
    /// The agent the calling process runs as.
    agent: CallerAgentClaimV1,
    /// The Run it started there, as that backend's receipt names it.
    #[serde(default)]
    run: Option<StartedRunV1>,
}

/// A Run the remote backend started: its operation there and its child.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct StartedRunV1 {
    operation_id: OperationIdV1,
    agent_id: AgentIdV1,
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
    let now = clock()?;
    state
        .store
        .introduce_client_link_agent(&ClientLinkIntroductionV1 {
            profile_id: body.profile_id.clone(),
            backend_id: destination.backend_id.clone(),
            agent_id: agent_id.clone(),
            introduced_at_ms: now,
        })
        .await
        .map_err(|error| WIRE.store_error(error))?;
    if let Some(run) = body.run {
        state
            .store
            .record_client_link_run(&ClientLinkRunV1 {
                profile_id: body.profile_id,
                backend_id: destination.backend_id,
                operation_id: run.operation_id,
                parent_agent_id: agent_id.clone(),
                child_agent_id: run.agent_id,
                recorded_at_ms: now,
            })
            .await
            .map_err(|error| WIRE.store_error(error))?;
    }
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
