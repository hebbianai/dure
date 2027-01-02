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
    AgentRuntimeBindingAuthorityV1, DomainStore as _, DomainStoreErrorV1,
};
use dure_backend_client::local_stream::LocalStream;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::BufReader;

use crate::agent_change_feed::{self, AgentChangeTopic};
use crate::agent_conversation_outcome::latest_turn_completed;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::hmux_session_inspection::HmuxSessionInspectionFailure;
use crate::{BackendDispatchError, BackendRequest, ServiceState, now_ms};
use dure_phone_hub::row_state::chat_count;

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
    reader: BufReader<LocalStream>,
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
    /// The store, or the Agent's Host, could not answer now. Asking again is
    /// safe.
    Unavailable,
}

/// The turns the Agent has finished in the count `terminal_epoch`, when this
/// backend can count them: by its conversation for a chat runtime, also once
/// stopped, and by its exact Host for a terminal one, also once it exited.
/// The runtimes it can name are the one it runs on, the one it stopped, and
/// both sides of a change of runtime.
///
/// `None` for a count it can't count, which gains no turn: one the Agent
/// left, one whose Host is gone, or any of an Agent it runs no runtime of.
/// While a change of runtime may still start its target, a count the store
/// does not name yet may be that target's, and the answer is unavailable.
async fn turns_finished(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    terminal_epoch: &str,
) -> Result<Option<u64>, RaiseRefusal> {
    let (runtimes, target_starting) = match read_from(&state.store, agent_id)
        .await
        .map_err(|_| RaiseRefusal::Unavailable)?
    {
        AgentRuntimeObservedV1::Stable { authority, .. } => (vec![*authority], false),
        AgentRuntimeObservedV1::Closed { close, .. } => {
            (vec![close.intent.source_authority], false)
        }
        AgentRuntimeObservedV1::Transitioning { transition, .. } => {
            // A dormant Agent starts its target only when woken.
            let starting =
                transition.target_authority.is_none() && transition.deferred_target.is_none();
            let mut runtimes = vec![transition.intent.source_authority];
            runtimes.extend(transition.target_authority);
            (runtimes, starting)
        }
        AgentRuntimeObservedV1::Unmanaged => (Vec::new(), false),
    };
    let named = runtimes.into_iter().find(|runtime| match runtime {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            chat_count(
                binding.interaction_session_id.as_str(),
                binding.timeline_epoch.as_str(),
            ) == terminal_epoch
        }
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            authority.terminal_epoch == terminal_epoch
        }
    });
    match named {
        None if target_starting => Err(RaiseRefusal::Unavailable),
        None => Ok(None),
        Some(AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding }) => {
            let newest = latest_turn_completed(&state.store, &binding)
                .await
                .map_err(|_| RaiseRefusal::Unavailable)?;
            Ok(Some(
                newest.and_then(|row| u64::try_from(row).ok()).unwrap_or(0),
            ))
        }
        Some(AgentRuntimeBindingAuthorityV1::NativeCli { authority }) => {
            match crate::query_hmux_with_lifecycle(
                &state.hmux_identity,
                &authority.binding.session_id,
                &authority.runtime_workspace_id,
                &crate::authority_stop_fence(&authority),
                true,
            )
            .await
            {
                Ok(host) => Ok(Some(host.turn_completed_count().unwrap_or(0))),
                // A Host that is slow, or a Hmux that changed, may still run.
                Err(
                    HmuxSessionInspectionFailure::DescriptorTimeout
                    | HmuxSessionInspectionFailure::RuntimeIdentityChanged,
                ) => Err(RaiseRefusal::Unavailable),
                // A Host that is gone or stale, or another generation, gains
                // no turn in this count.
                Err(_) => Ok(None),
            }
        }
    }
}

/// Raises one Agent's mark in one turn count, and names the Agent to the
/// clients that show it when the mark rose. The one path every writer takes:
/// the `agent_read.mark` operation, and a phone through this backend's hub.
///
/// A mark is held to the turns the Agent has finished in its count, wherever
/// this backend can count them: a client with a stale or wrong count never
/// reads a result before it exists.
pub(crate) async fn raise(
    state: &ServiceState,
    mark: &AgentReadMarkV1,
) -> Result<AgentReadMarkWriteV1, RaiseRefusal> {
    raise_for(state, mark, None).await
}

/// Like [`raise`], naming `acting_phone` when a paired phone raised the mark
/// so it is excluded from background wakes while other phones still wake (#5689).
pub(crate) async fn raise_for(
    state: &ServiceState,
    mark: &AgentReadMarkV1,
    acting_phone: Option<&str>,
) -> Result<AgentReadMarkWriteV1, RaiseRefusal> {
    mark.validate().map_err(|_| RaiseRefusal::Invalid)?;
    if state
        .store
        .agent(&mark.agent_id)
        .await
        .map_err(|_| RaiseRefusal::Unavailable)?
        .is_none()
    {
        return Err(RaiseRefusal::AgentNotFound);
    }
    let finished = turns_finished(state, &mark.agent_id, &mark.terminal_epoch).await?;
    let held = AgentReadMarkV1 {
        read_through: finished.map_or(mark.read_through, |turns| mark.read_through.min(turns)),
        ..mark.clone()
    };
    let at_ms = now_ms().map_err(|_| RaiseRefusal::Unavailable)?;
    let written = state
        .store
        .advance_agent_read_mark(&held, at_ms)
        .await
        .map_err(|error| match error {
            DomainStoreErrorV1::NotFound { .. } => RaiseRefusal::AgentNotFound,
            DomainStoreErrorV1::InvalidRecord { .. } => RaiseRefusal::Invalid,
            _ => RaiseRefusal::Unavailable,
        })?;
    if written.changed {
        state.agent_read_changes.announce(&written.mark.agent_id);
    }
    if let Some(wakes) = state.phone_hub.wakes() {
        wakes.observe_agent_read(
            written.mark.agent_id.as_str(),
            &written.mark.terminal_epoch,
            written.mark.read_through,
            acting_phone,
        );
    }
    Ok(written)
}

/// `agent_read.mark`: answers with the mark as it stands, which a late or
/// repeated write leaves higher than it asked, and a write past the turns
/// the Agent has finished leaves lower.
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
