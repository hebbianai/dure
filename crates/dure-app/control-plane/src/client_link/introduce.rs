//! `client_link.introduce` (#1799, slice 3c): an agent of this computer
//! that started a Run on the backend a profile reaches is introduced to it,
//! so that a consent of the `introduced` scope lets that backend's agents
//! message it. This computer's CLI records it once that backend started the
//! Run; the remote can't. `client_link.record_run` (slice 4) records the Run
//! itself, its operation there and its child, before the Run starts, so that
//! its child's first result finds it: only results of a recorded Run are
//! accepted from that backend, and only for the agent that started it.
//! `client_link.client` names this computer as the remote backends know it,
//! and the calling agent, which the Run records as its parent, and records
//! nothing.

use dure_app::{AgentIdV1, ClientLinkIntroductionV1, ClientLinkRunV1, DomainStore, OperationIdV1};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{WIRE, link::this_client, profile_now};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::capability_wire::clock;
use crate::{BackendDispatchError, ServiceState};

pub(crate) const INTRODUCE: &str = "client_link.introduce";
pub(crate) const RECORD_RUN: &str = "client_link.record_run";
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
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RecordRunBodyV1 {
    schema_version: u16,
    profile_id: String,
    /// The agent the calling process runs as, which starts the Run.
    agent: CallerAgentClaimV1,
    /// The Run as that backend planned it: its operation and its child.
    run: PlannedRunV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PlannedRunV1 {
    operation_id: OperationIdV1,
    agent_id: AgentIdV1,
}

pub(super) async fn introduce(
    state: &ServiceState,
    body: IntroduceBodyV1,
) -> Result<Value, BackendDispatchError> {
    WIRE.schema(body.schema_version)?;
    // A profile of this computer's that reaches a remote backend over SSH.
    // Every backend names itself alike, so the one it expects doesn't tell
    // servers apart: an introduction goes when its profile is removed.
    let destination = profile_now(state, &body.profile_id)?.destination;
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

/// Records a Run an agent of this computer is about to start on the backend
/// a profile reaches, as that backend planned it, before it starts. It
/// introduces nobody: that waits until the backend started the Run.
pub(super) async fn record_run(
    state: &ServiceState,
    body: RecordRunBodyV1,
) -> Result<Value, BackendDispatchError> {
    WIRE.schema(body.schema_version)?;
    let destination = profile_now(state, &body.profile_id)?.destination;
    let agent_id = agent(state, &body.agent).await?;
    let client = this_client(state)
        .await
        .map_err(|_| BackendDispatchError::from("client_link_store_failed"))?;
    state
        .store
        .record_client_link_run(&ClientLinkRunV1 {
            profile_id: body.profile_id,
            backend_id: destination.backend_id,
            operation_id: body.run.operation_id,
            parent_agent_id: agent_id.clone(),
            child_agent_id: body.run.agent_id,
            recorded_at_ms: clock()?,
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
    // Like a local Run, a remote Run can be started by a command still
    // running in an earlier Session. Only its sole recorded owner qualifies.
    let agent_id = match (&claim.agent_id, &claim.session) {
        (None, Some(session)) if claim.is_valid() => {
            crate::agent_spawn_parents::session_agent(&state.store, session).await?
        }
        _ => claim.agent(state).await,
    }
    .ok_or_else(unknown)?;
    state
        .store
        .agent(&agent_id)
        .await
        .map_err(|error| WIRE.store_error(error))?
        .ok_or_else(unknown)?;
    Ok(agent_id)
}
