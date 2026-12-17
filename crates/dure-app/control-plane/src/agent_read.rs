//! How far the person has read each Agent's results (#2056), kept by the
//! backend that hosts the Agent so the desktop and the phone read one fact.
//! A mark says "read through turn N" in one of the Agent's turn counts
//! ([`dure_app::AgentReadMarkV1`]); a write only raises it.
//!
//! - `agent_read.marks` reads every mark of the Agents named.
//! - `agent_read.mark` raises one Agent's mark in one turn count. The
//!   desktop writes it when the person looks at the Agent.
//! - `agent_read.changes.subscribe` names the Agents whose mark rose, so a
//!   client that did not write it (another window, the phone's computer)
//!   reads them again.
//!
//! A phone raises a mark through this backend's hub (`phone_hub/reads.rs`),
//! on the same path. All three operations are gated by the one
//! `agent_read.v1` capability. A mark carries
//! no authority and changes nothing the Agent does.
use std::collections::BTreeSet;
use std::io;
use std::sync::Arc;

use dure_app::{
    AGENT_READ_MARK_SCHEMA_VERSION_V1, AgentIdV1, AgentReadMarkV1, AgentReadMarkWriteV1,
    DomainStoreErrorV1,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::net::UnixStream;

use crate::agent_change_feed::{self, AgentChangeTopic};
use crate::{BackendDispatchError, BackendRequest, ServiceState, now_ms};

pub(crate) const MARKS_OPERATION: &str = "agent_read.marks";
pub(crate) const MARK_OPERATION: &str = "agent_read.mark";
pub const SUBSCRIBE_OPERATION: &str = "agent_read.changes.subscribe";
/// The most Agents one read names.
pub(crate) const MAX_AGENTS: usize = 128;

/// The backend's read mark announcements.
pub(crate) fn changes_topic() -> AgentChangeTopic {
    AgentChangeTopic::new(
        "agent_read.changes",
        "agent_read_changes_request_invalid",
        "agent_read_changes_closed",
    )
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<UnixStream>,
    request: BackendRequest,
) -> io::Result<()> {
    agent_change_feed::handle_subscription(state, reader, request, |state| {
        &state.agent_read_changes
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MarksBodyV1 {
    schema_version: u16,
    agent_ids: Vec<AgentIdV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MarkBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    terminal_epoch: String,
    read_through: u64,
}

fn unavailable() -> BackendDispatchError {
    BackendDispatchError::from("agent_read_unavailable")
}

fn request_invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_read_request_invalid")
}

/// Every mark of the Agents a request names, each Agent once. Another
/// schema, no Agent, or more than [`MAX_AGENTS`] is not a request.
pub(crate) async fn marks(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: MarksBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    let mut seen = BTreeSet::new();
    let agent_ids: Vec<_> = body
        .agent_ids
        .into_iter()
        .filter(|agent_id| seen.insert(agent_id.clone()))
        .collect();
    if body.schema_version != AGENT_READ_MARK_SCHEMA_VERSION_V1
        || agent_ids.is_empty()
        || agent_ids.len() > MAX_AGENTS
    {
        return Err(request_invalid());
    }
    let marks = state
        .store
        .agent_read_marks(&agent_ids)
        .await
        .map_err(|_| unavailable())?;
    Ok(json!({ "schemaVersion": 1, "marks": marks }))
}

/// Why a mark was not raised.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum RaiseRefusal {
    /// The mark names no count, or a turn past what a mark holds.
    Invalid,
    /// This backend does not know the Agent, or removed it.
    AgentNotFound,
    /// The store could not take it now.
    Unavailable,
}

/// Raises one Agent's mark in one turn count, and names the Agent to the
/// clients that show it when the mark rose. The one path every writer takes:
/// the `agent_read.mark` operation, and a phone through this backend's hub.
pub(crate) async fn raise(
    state: &ServiceState,
    mark: &AgentReadMarkV1,
) -> Result<AgentReadMarkWriteV1, RaiseRefusal> {
    mark.validate().map_err(|_| RaiseRefusal::Invalid)?;
    let at_ms = now_ms().map_err(|_| RaiseRefusal::Unavailable)?;
    let written = state
        .store
        .advance_agent_read_mark(mark, at_ms)
        .await
        .map_err(|error| match error {
            DomainStoreErrorV1::NotFound { .. } => RaiseRefusal::AgentNotFound,
            DomainStoreErrorV1::InvalidRecord { .. } => RaiseRefusal::Invalid,
            _ => RaiseRefusal::Unavailable,
        })?;
    if written.changed {
        state.agent_read_changes.announce(&written.mark.agent_id);
    }
    Ok(written)
}

/// `agent_read.mark`: answers with the mark as it stands, which a late or
/// repeated write leaves higher than it asked.
pub(crate) async fn mark(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: MarkBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != AGENT_READ_MARK_SCHEMA_VERSION_V1 {
        return Err(request_invalid());
    }
    let mark = AgentReadMarkV1 {
        agent_id: body.agent_id,
        terminal_epoch: body.terminal_epoch,
        read_through: body.read_through,
    };
    let written = raise(state, &mark).await.map_err(|refusal| match refusal {
        RaiseRefusal::Invalid => request_invalid(),
        RaiseRefusal::AgentNotFound => BackendDispatchError::terminal("agent_read_agent_not_found"),
        RaiseRefusal::Unavailable => unavailable(),
    })?;
    Ok(json!({
        "schemaVersion": 1,
        "mark": written.mark,
        "changed": written.changed,
    }))
}
