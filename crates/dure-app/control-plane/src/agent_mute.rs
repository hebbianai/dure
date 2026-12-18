//! Whether the person muted each Agent's alerts (#2247), kept by the backend
//! that runs the Agent, so every computer and phone that reaches it reads and
//! changes one fact ([`dure_app::AgentMuteV1`]).
//!
//! - `agent_mute.list` reads it for the Agents named, where anybody set it.
//! - `agent_mute.set` sets it for one Agent. The write taken last holds.
//! - `agent_mute.changes.subscribe` names the Agents it changed for, so a
//!   client that did not change it reads them again.
//!
//! All three are gated by the one `agent_mute.v1` capability. A mute changes
//! nothing the Agent does, and never hides that it needs the person.
use std::collections::BTreeSet;
use std::io;
use std::sync::Arc;

use dure_app::{
    AGENT_MUTE_SCHEMA_VERSION_V1, AgentIdV1, AgentMuteV1, AgentMuteWriteV1, DomainStoreErrorV1,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::net::UnixStream;

use crate::agent_change_feed::{self, AgentChangeTopic};
use crate::{BackendDispatchError, BackendRequest, ServiceState, now_ms};

pub(crate) const LIST_OPERATION: &str = "agent_mute.list";
pub(crate) const SET_OPERATION: &str = "agent_mute.set";
pub const SUBSCRIBE_OPERATION: &str = "agent_mute.changes.subscribe";
/// The most Agents one read names.
pub(crate) const MAX_AGENTS: usize = 128;

/// The backend's mute announcements.
pub(crate) fn changes_topic() -> AgentChangeTopic {
    AgentChangeTopic::new(
        "agent_mute.changes",
        "agent_mute_changes_request_invalid",
        "agent_mute_changes_closed",
    )
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<UnixStream>,
    request: BackendRequest,
) -> io::Result<()> {
    agent_change_feed::handle_subscription(state, reader, request, |state| {
        &state.agent_mute_changes
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBodyV1 {
    schema_version: u16,
    agent_ids: Vec<AgentIdV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    muted: bool,
    /// A client kept it from before backends held mutes. It counts only for an
    /// Agent nobody has set here: the person may have decided since.
    #[serde(default)]
    initial: bool,
}

fn unavailable() -> BackendDispatchError {
    BackendDispatchError::from("agent_mute_unavailable")
}

fn request_invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_mute_request_invalid")
}

/// The Agents named that anybody set this for, each once. Another schema, no
/// Agent, or more than [`MAX_AGENTS`] is not a request.
pub(crate) async fn list(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: ListBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    let agent_ids: BTreeSet<_> = body.agent_ids.into_iter().collect();
    if body.schema_version != AGENT_MUTE_SCHEMA_VERSION_V1
        || agent_ids.is_empty()
        || agent_ids.len() > MAX_AGENTS
    {
        return Err(request_invalid());
    }
    let agent_ids: Vec<_> = agent_ids.into_iter().collect();
    let mutes = state
        .store
        .agent_mutes_of(&agent_ids)
        .await
        .map_err(|_| unavailable())?;
    Ok(json!({ "schemaVersion": 1, "mutes": mutes }))
}

/// Why a mute was not set.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SetRefusal {
    /// This backend does not know the Agent, or removed it.
    AgentNotFound,
    /// The store could not answer now. Asking again is safe.
    Unavailable,
}

/// Sets one Agent's mute, and names the Agent to the clients that show it when
/// that changed it. The one path every writer takes.
pub(crate) async fn set(
    state: &ServiceState,
    mute: &AgentMuteV1,
    initial: bool,
) -> Result<AgentMuteWriteV1, SetRefusal> {
    let at_ms = now_ms().map_err(|_| SetRefusal::Unavailable)?;
    let written = state
        .store
        .set_agent_mute(mute, initial, at_ms)
        .await
        .map_err(|error| match error {
            DomainStoreErrorV1::NotFound { .. } => SetRefusal::AgentNotFound,
            _ => SetRefusal::Unavailable,
        })?;
    if written.changed {
        state.agent_mute_changes.announce(&written.mute.agent_id);
    }
    Ok(written)
}

/// `agent_mute.set`: answers with the mute as it stands, which an initial
/// write may find set otherwise.
pub(crate) async fn set_request(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: SetBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != AGENT_MUTE_SCHEMA_VERSION_V1 {
        return Err(request_invalid());
    }
    let mute = AgentMuteV1 {
        agent_id: body.agent_id,
        muted: body.muted,
    };
    let written = set(state, &mute, body.initial)
        .await
        .map_err(|refusal| match refusal {
            SetRefusal::AgentNotFound => {
                BackendDispatchError::terminal("agent_mute_agent_not_found")
            }
            SetRefusal::Unavailable => unavailable(),
        })?;
    Ok(json!({
        "schemaVersion": 1,
        "mute": written.mute,
        "changed": written.changed,
    }))
}
