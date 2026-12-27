//! Whether the person muted each Agent's alerts (#2247), kept by the backend
//! that runs the Agent, so every computer and phone that reaches it reads and
//! changes one fact ([`dure_app::AgentMuteV1`]).
//!
//! - `agent_mute.list` reads it for the Agents named, where anybody set it.
//! - `agent_mute.set` sets it for one Agent. The change taken last holds, and
//!   one a client kept from before only where nobody has set it.
//! - `agent_mute.changes.subscribe` names the Agents it changed for, so a
//!   client that did not change it reads them again.
//!
//! All three are gated by the one `agent_mute.v1` capability. A mute changes
//! nothing the Agent does, and never hides that it needs the person.
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::{Arc, PoisonError, RwLock};

use dure_app::{
    AGENT_MUTE_SCHEMA_VERSION_V1, AgentIdV1, AgentMuteV1, AgentMuteWriteV1, DomainStoreErrorV1,
};
use dure_app_sqlite::SqliteDomainStore;
use dure_backend_client::local_stream::LocalStream;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::BufReader;

use crate::agent_change_feed::{self, AgentChangeTopic};
use crate::{BackendDispatchError, BackendRequest, ServiceState};

pub(crate) const LIST_OPERATION: &str = "agent_mute.list";
pub(crate) const SET_OPERATION: &str = "agent_mute.set";
pub const SUBSCRIBE_OPERATION: &str = "agent_mute.changes.subscribe";
/// The most Agents one read names.
pub(crate) const MAX_AGENTS: usize = 128;

/// The mutes this backend holds, and who hears of a change.
pub(crate) struct AgentMutes {
    store: Arc<SqliteDomainStore>,
    /// What the store holds, for this backend's phone hub: it asks on every
    /// alert and every row, and can't wait for the store.
    held: RwLock<BTreeMap<AgentIdV1, bool>>,
    /// Held from the store's write until it is kept in `held`, so that the last
    /// one stored is the last one kept.
    writing: tokio::sync::Mutex<()>,
    changes: AgentChangeTopic,
}

/// Why a mute was not set.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SetRefusal {
    /// This backend does not know the Agent, or removed it.
    AgentNotFound,
    /// The store could not answer.
    Unavailable,
}

impl AgentMutes {
    pub(crate) fn new(store: Arc<SqliteDomainStore>) -> Arc<Self> {
        Arc::new(Self {
            store,
            held: RwLock::default(),
            writing: tokio::sync::Mutex::default(),
            changes: AgentChangeTopic::new(
                "agent_mute.changes",
                "agent_mute_changes_request_invalid",
                "agent_mute_changes_closed",
            ),
        })
    }

    /// Whether the Agent is muted, where anybody set that here.
    pub(crate) fn held(&self, agent_id: &str) -> Option<bool> {
        let agent_id = AgentIdV1::new(agent_id).ok()?;
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        held.get(&agent_id).copied()
    }

    fn keep(&self, mutes: impl IntoIterator<Item = AgentMuteV1>) {
        let mut held = self.held.write().unwrap_or_else(PoisonError::into_inner);
        held.extend(mutes.into_iter().map(|mute| (mute.agent_id, mute.muted)));
    }

    /// Keeps what the store holds, before a hub asks: another backend may have
    /// written it since this one began.
    pub(crate) async fn recall(&self) -> Result<(), DomainStoreErrorV1> {
        let _writing = self.writing.lock().await;
        self.keep(self.store.agent_mutes().await?);
        Ok(())
    }

    /// Sets one Agent's mute, and names the Agent to the clients that show it
    /// when that changed it. The one path every writer takes.
    ///
    /// It runs to its end also when the caller stops waiting. The store may have
    /// taken the write by then, and a change nobody was told of would stay
    /// wrong here and on every other screen: asking again finds nothing to change.
    pub(crate) async fn set(
        self: &Arc<Self>,
        mute: AgentMuteV1,
        initial: bool,
    ) -> Result<AgentMuteWriteV1, SetRefusal> {
        let mutes = Arc::clone(self);
        tokio::spawn(async move {
            let writing = mutes.writing.lock().await;
            let written = mutes.store.set_agent_mute(&mute, initial).await?;
            mutes.keep([written.mute.clone()]);
            drop(writing);
            if written.changed {
                mutes.changes.announce(&written.mute.agent_id);
            }
            Ok(written)
        })
        .await
        .map_err(|_| SetRefusal::Unavailable)?
        .map_err(|error| match error {
            DomainStoreErrorV1::NotFound { .. } => SetRefusal::AgentNotFound,
            _ => SetRefusal::Unavailable,
        })
    }

    #[cfg(test)]
    pub(crate) fn feed(&self) -> agent_change_feed::AgentChangeFeed {
        self.changes.feed_with_coalesce(std::time::Duration::ZERO)
    }
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
) -> io::Result<()> {
    agent_change_feed::handle_subscription(state, reader, request, |state| {
        &state.agent_mutes.changes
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
        .agent_mutes
        .store
        .agent_mutes_of(&agent_ids)
        .await
        .map_err(|_| unavailable())?;
    Ok(json!({ "schemaVersion": 1, "mutes": mutes }))
}

/// `agent_mute.set`: answers with the mute as it stands, which an initial
/// write may find set otherwise.
pub(crate) async fn set(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let body: SetBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != AGENT_MUTE_SCHEMA_VERSION_V1 {
        return Err(request_invalid());
    }
    let mute = AgentMuteV1 {
        agent_id: body.agent_id,
        muted: body.muted,
    };
    let written =
        state
            .agent_mutes
            .set(mute, body.initial)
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
