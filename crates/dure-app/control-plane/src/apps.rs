//! Reads through the installed MCP bridge. A desktop connection supplies
//! exactly one operation. No agent request can install one, pass a URL or
//! choose an upstream method. Without a connected desktop the map is empty.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use dure_app::app_sign_in::ConnectionId;
use dure_app::{AgentIdV1, AgentSpawnParentV1, DomainStore as _, ProjectIdV1};
use dure_team::id::AgentRef;
use hmux_client::ProcessDescriptor;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::agent_spawn_parent_claim::{CurrentBinding, current_binding};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::phone_hub::{personal_ops, personal_secret};
use crate::{BackendDispatchError, BackendRequest, ServiceState};

pub(super) const OPERATION: &str = "apps.read";
pub(super) const CAPABILITY: &str = "apps.read.v1";

/// A grant change replaces the whole entry. A read still in flight must
/// find that same entry before returning anything, even after reconnect.
pub(super) type Connections = RwLock<BTreeMap<ConnectionId, Arc<Connection>>>;

pub(super) struct Connection {
    pub account: String,
    pub projects: BTreeSet<ProjectIdV1>,
    /// The desktop keeps the sign-in and returns only plain thread text.
    pub get_thread: Box<dyn Fn(&str) -> Option<String> + Send + Sync>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Read {
    schema_version: u16,
    session: AgentSpawnParentV1,
    connection_id: ConnectionId,
    thread_id: String,
}

#[derive(PartialEq)]
struct Caller {
    agent: AgentIdV1,
    root: ProcessDescriptor,
    project: ProjectIdV1,
}

async fn caller(
    state: &ServiceState,
    peer: &personal_secret::Peer,
    session: &AgentSpawnParentV1,
) -> Option<Caller> {
    let claim = CallerAgentClaimV1 {
        agent_id: None,
        session: Some(session.clone()),
    };
    let (sender, root) = personal_secret::the_agent(state, Some(peer), &claim)
        .await
        .ok()?;
    let agent = sender.agent_id;
    if !matches!(current_binding(state, &agent).await, CurrentBinding::Terminal(bound) if bound == *session)
    {
        return None;
    }
    let opened = personal_ops::existing(state).await.ok()??;
    let home = personal_ops::home_of(state).ok()?;
    let id = AgentRef::new(agent.as_str()).ok()?;
    if !opened.private_agent(home, id).await.ok()? {
        return None;
    }
    let workspace = state
        .store
        .workspace(sender.workspace_id.as_ref()?)
        .await
        .ok()??;
    Some(Caller {
        agent,
        root,
        project: workspace.project_id,
    })
}

fn refused() -> BackendDispatchError {
    BackendDispatchError::terminal("apps_read_unavailable")
}

pub(super) async fn read(
    state: &ServiceState,
    peer: Option<&personal_secret::Peer>,
    request: &BackendRequest,
) -> Result<Value, BackendDispatchError> {
    let peer = peer.ok_or_else(refused)?;
    if !request
        .expected
        .required_capabilities
        .iter()
        .any(|name| name == CAPABILITY)
    {
        return Err(refused());
    }
    let body: Read = serde_json::from_value(request.body.clone()).map_err(|_| refused())?;
    if body.schema_version != 1
        || !(1..=128).contains(&body.thread_id.len())
        || !body
            .thread_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric())
    {
        return Err(refused());
    }
    let active = || state.mail.read().ok()?.get(&body.connection_id).cloned();
    let connection = active().ok_or_else(refused)?;
    let before = caller(state, peer, &body.session)
        .await
        .ok_or_else(refused)?;
    if !connection.projects.contains(&before.project) || !state.is_mutation_authority() {
        return Err(refused());
    }
    let reader = Arc::clone(&connection);
    let thread = body.thread_id.clone();
    let text = tokio::task::spawn_blocking(move || (reader.get_thread)(&thread))
        .await
        .ok()
        .flatten()
        .ok_or_else(refused)?;
    if text.len() > 256 * 1024
        || caller(state, peer, &body.session).await != Some(before)
        || !state.is_mutation_authority()
        || !active().is_some_and(|now| Arc::ptr_eq(&now, &connection))
    {
        return Err(refused());
    }
    Ok(json!({
        "schemaVersion": 1, "account": connection.account,
        "connectionId": body.connection_id, "threadId": body.thread_id, "text": text
    }))
}
