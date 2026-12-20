//! What each Agent is called (#1978), kept by the backend that runs it, so the
//! app, the CLI, this backend's own CLI, its phone hub and its alerts read one
//! name ([`dure_app::AgentNameV1`]): the Agent record's display name.
//!
//! - `agent_name.list` reads the names of the Agents named, or finds the
//!   Agents somebody gave a name, which `dure runs` selects by.
//! - `agent_name.set` renames one Agent. Without a `caller` a person asks, and
//!   may rename any Agent. With one an agent asks: it may rename itself and
//!   the Agents under it ([`agent_manager::is_under`]), never a name a person
//!   gave. A caller that names only a Session no Agent is bound to is a
//!   person in a Dure terminal pane.
//! - `agent_name.changes.subscribe` names the Agents whose name changed, so a
//!   client that did not rename it reads them again.
//!
//! All three are gated by the one `agent_name.v1` capability. Who asks is what
//! the request says, as for the `dure send` header: no authenticated identity.
use std::collections::BTreeSet;
use std::io;
use std::sync::Arc;

use dure_app::{
    AGENT_NAME_SCHEMA_VERSION_V1, AgentIdV1, AgentNameInputV1, AgentNamedByV1, AgentRenameV1,
    DomainStoreErrorV1,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::net::UnixStream;

use crate::agent_change_feed::{self, AgentChangeTopic};
use crate::agent_manager;
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::{BackendDispatchError, BackendRequest, ServiceState};

pub(crate) const LIST_OPERATION: &str = "agent_name.list";
pub(crate) const SET_OPERATION: &str = "agent_name.set";
pub const SUBSCRIBE_OPERATION: &str = "agent_name.changes.subscribe";
/// The most Agents one read names.
pub(crate) const MAX_AGENTS: usize = 128;

/// The backend's name change announcements.
pub(crate) fn changes_topic() -> AgentChangeTopic {
    AgentChangeTopic::new(
        "agent_name.changes",
        "agent_name_changes_request_invalid",
        "agent_name_changes_closed",
    )
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<UnixStream>,
    request: BackendRequest,
) -> io::Result<()> {
    agent_change_feed::handle_subscription(state, reader, request, |state| {
        &state.agent_name_changes
    })
    .await
}

/// Either the Agents to name, or the name to find the Agents of.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBodyV1 {
    schema_version: u16,
    #[serde(default)]
    agent_ids: Option<Vec<AgentIdV1>>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    name: String,
    /// A person's name a client kept from before backends kept names. It
    /// counts where no person has named the Agent here.
    #[serde(default)]
    initial: bool,
    /// The agent that asks, as its environment claims it. None for a person.
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

fn unavailable() -> BackendDispatchError {
    BackendDispatchError::from("agent_name_unavailable")
}

fn request_invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_name_request_invalid")
}

/// The names of the Agents named that this backend knows, each once, or of
/// at most [`MAX_AGENTS`] Agents somebody gave `name`. Another schema, both
/// or neither, no Agent, more than [`MAX_AGENTS`] or a name no Agent could
/// have is not a request.
pub(crate) async fn list(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: ListBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != AGENT_NAME_SCHEMA_VERSION_V1 {
        return Err(request_invalid());
    }
    let names = match (body.agent_ids, body.name) {
        (Some(agent_ids), None) => {
            let agent_ids: BTreeSet<_> = agent_ids.into_iter().collect();
            if agent_ids.is_empty() || agent_ids.len() > MAX_AGENTS {
                return Err(request_invalid());
            }
            let agent_ids: Vec<_> = agent_ids.into_iter().collect();
            state.store.agent_names_of(&agent_ids).await
        }
        (None, Some(name)) => {
            let name = AgentNameInputV1::new(&name).map_err(|_| request_invalid())?;
            state.store.agents_given_name(&name, MAX_AGENTS).await
        }
        _ => return Err(request_invalid()),
    }
    .map_err(|_| unavailable())?;
    Ok(json!({ "schemaVersion": 1, "names": names }))
}

/// `agent_name.set`: answers with the name as it stands, which an initial
/// rename may find given otherwise.
pub(crate) async fn set(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let body: SetBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != AGENT_NAME_SCHEMA_VERSION_V1
        || (body.initial && body.caller.is_some())
        || body
            .caller
            .as_ref()
            .is_some_and(|caller| !caller.is_valid())
    {
        return Err(request_invalid());
    }
    let name = AgentNameInputV1::new(&body.name)
        .map_err(|_| BackendDispatchError::terminal("agent_name_invalid"))?;
    let by = match &body.caller {
        None => AgentNamedByV1::Person,
        Some(caller) => match caller.agent(state).await {
            None => AgentNamedByV1::Person,
            Some(caller) => {
                if caller != body.agent_id
                    && !agent_manager::is_under(&state.store, &body.agent_id, &caller).await?
                {
                    return Err(BackendDispatchError::terminal(
                        "agent_name_not_under_caller",
                    ));
                }
                AgentNamedByV1::Agent
            }
        },
    };
    match state
        .store
        .rename_agent(&body.agent_id, &name, by, body.initial)
        .await
    {
        Ok(AgentRenameV1::Renamed { name, changed }) => {
            if changed {
                state.agent_name_changes.announce(&name.agent_id);
            }
            Ok(json!({ "schemaVersion": 1, "name": name, "changed": changed }))
        }
        Ok(AgentRenameV1::NamedByPerson(_)) => {
            Err(BackendDispatchError::terminal("agent_name_named_by_person"))
        }
        Err(DomainStoreErrorV1::NotFound { .. }) => {
            Err(BackendDispatchError::terminal("agent_name_agent_not_found"))
        }
        Err(_) => Err(unavailable()),
    }
}
