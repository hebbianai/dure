//! Reads through the installed MCP bridge. A desktop connection supplies
//! only reads for the projects it names. No agent request can install one, pass a URL or
//! choose an upstream method. Without a connected desktop the map is empty.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use dure_app::app_sign_in::{
    ConnectionIdV1,
    relay::{
        ActionV1 as Action, AnswerV1 as Answer, MAX_HEADER_BYTES, MAX_THREADS,
        ProjectV1 as Project, QueryV1 as Query, messages_fit,
    },
};
use dure_app::{
    AgentIdV1, AgentSpawnJournalStore as _, AgentSpawnParentV1, DomainStore as _, ProjectIdV1,
};
use dure_team::host::{FEATURES, feature::AGENTS};
use hmux_client::ProcessDescriptor;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::agent_spawn_parent_claim::{CurrentBinding, current_binding};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::phone_hub::personal_secret;
use crate::project_catalog::{ProjectAuthority, ProjectCatalog};
use crate::{BackendDispatchError, BackendRequest, ServiceState};

mod relay;
pub(super) use relay::register;

const LIST: &str = "apps.list";
const SEARCH: &str = "apps.search";
pub(super) const OPERATION: &str = "apps.read";
pub(super) const CAPABILITY: &str = "apps.read.v1";

/// A grant change replaces the whole entry. A read still in flight must
/// find that same entry before returning anything, even after reconnect.
pub(super) type Connections = RwLock<BTreeMap<ConnectionIdV1, Arc<Connection>>>;

pub(super) type Job = (Query, oneshot::Sender<Answer>);

/// A bounded FIFO per desktop. Keep room in the backend's request pool
/// for other tools even while a mailbox is slow.
pub(super) fn queue() -> (mpsc::Sender<Job>, mpsc::Receiver<Job>) {
    mpsc::channel(8)
}

pub(super) struct Connection {
    pub account: String,
    pub projects: BTreeSet<Project>,
    pub desktop: mpsc::Sender<Job>,
}

pub(super) fn operation(name: &str) -> bool {
    matches!(name, OPERATION | LIST | SEARCH)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    session: AgentSpawnParentV1,
    connection_id: Option<ConnectionIdV1>,
    thread_id: Option<String>,
    query: Option<String>,
}

fn thread_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

#[derive(PartialEq)]
struct Caller {
    agent: AgentIdV1,
    root: ProcessDescriptor,
    project: Project,
}

/// Team hosts refuse registration and seating at the feature gate. Personal
/// rooms have just one person. Fail closed if team seats become possible,
/// until we can check membership across all hosts for this exact agent.
pub(super) fn private_by_construction(team_features: &[&str]) -> bool {
    !team_features.contains(&AGENTS)
}

pub(super) fn registered(
    catalog: &ProjectCatalog,
    scope: &str,
    id: &ProjectIdV1,
) -> Option<Project> {
    let authority = catalog.project(id.as_str())?;
    let pin = authority.projection();
    Some(Project {
        id: id.clone(),
        scope_id: scope.into(),
        root_id: pin.root_id.clone(),
        repository_id: pin.repository_id.clone(),
    })
}

async fn caller(
    state: &ServiceState,
    peer: &personal_secret::Peer,
    session: &AgentSpawnParentV1,
) -> Option<Caller> {
    if !private_by_construction(FEATURES) {
        return None;
    }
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
    let workspace = state
        .store
        .workspace(sender.workspace_id.as_ref()?)
        .await
        .ok()??;
    let project = project_of(state, &agent, &workspace).await?;
    Some(Caller {
        agent,
        root,
        project,
    })
}

pub(super) async fn project_of(
    state: &ServiceState,
    agent: &AgentIdV1,
    workspace: &dure_app::WorkspaceRecordV1,
) -> Option<Project> {
    let id = workspace.project_id.clone();
    let record = state.store.project(&id).await.ok()??;
    let catalog = crate::projects_catalog_before_effects(state).await.ok()?;
    let project = registered(&catalog, &state.scope_id, &id)?;
    let authority = catalog.project(id.as_str())?;
    // A new registration at the same path must not relabel an older Run.
    // Direct desktop launches have no Run receipt. After an explicit move
    // to a different project it is the destination's authority that applies.
    if let Some(intent) =
        crate::agent_runtime_projection_context::committed_move(state, agent, workspace)
            .await
            .ok()?
    {
        crate::agent_runtime_transition_apply::project_move::verify_target_project(state, &intent)
            .await
            .ok()?;
    } else if let Some(run) = state
        .store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .ok()?
    {
        crate::agent_spawn_apply::validate_project_authority(&run, &authority).ok()?;
    }
    // A slug can also name an unregistered folder. Check the agent's recorded
    // root and reobserve its pins, even when the catalog file hasn't changed.
    if authority.root() != std::path::Path::new(&record.root_path) {
        return None;
    }
    let home = state.credential_profiles.dure_home().to_owned();
    let observed = tokio::task::spawn_blocking(move || {
        ProjectAuthority::for_folder(
            id.as_str().into(),
            record.display_name,
            record.root_path,
            &home,
        )
    })
    .await
    .ok()?
    .ok()?;
    if observed.projection().root_id != project.root_id
        || observed.projection().repository_id != project.repository_id
    {
        return None;
    }
    Some(project)
}

fn unavailable() -> BackendDispatchError {
    // Refusal harm (access): distinguishing a missing mailbox from an ungranted one reveals private accounts to other projects.
    BackendDispatchError::terminal("backend_operation_unavailable")
}

fn retry() -> BackendDispatchError {
    BackendDispatchError::retry_same("backend_busy", "mail is busy or temporarily unavailable")
}

fn too_long() -> BackendDispatchError {
    BackendDispatchError::terminal("message_too_large")
}

pub(super) async fn read(
    state: &ServiceState,
    peer: Option<&personal_secret::Peer>,
    request: &BackendRequest,
) -> Result<Value, BackendDispatchError> {
    let peer = peer.ok_or_else(retry)?;
    let name = request.operation.as_str();
    let capability = match name {
        LIST => "apps.list.v1",
        SEARCH => "apps.search.v1",
        OPERATION => CAPABILITY,
        _ => return Err(retry()),
    };
    if !request
        .expected
        .required_capabilities
        .iter()
        .any(|cap| cap == capability)
        || request
            .body
            .as_object()
            .is_none_or(|body| body.values().any(Value::is_null))
    {
        return Err(retry());
    }
    let body: Request = serde_json::from_value(request.body.clone()).map_err(|_| retry())?;
    if body.schema_version != 1 || !state.is_mutation_authority() {
        return Err(retry());
    }
    let before = caller(state, peer, &body.session).await.ok_or_else(retry)?;
    let (id, action) = match (name, body.connection_id, body.thread_id, body.query) {
        (LIST, None, None, None) => {
            let mail = state.mail.read().map_err(|_| retry())?;
            let connections = mail
                .iter()
                .filter(|(_, connection)| connection.projects.contains(&before.project))
                .map(|(id, connection)| json!({"connectionId":id, "account":connection.account}))
                .collect::<Vec<_>>();
            return Ok(json!({"schemaVersion":1, "connections":connections}));
        }
        (SEARCH, Some(id), None, Some(query))
            if !query.trim().is_empty()
                && query.len() <= 1024
                && !query.contains(char::is_control) =>
        {
            (id, Action::Search(query))
        }
        (OPERATION, Some(id), Some(thread), None) if thread_id(&thread) => {
            (id, Action::Read(thread))
        }
        _ => return Err(retry()),
    };
    let active = || state.mail.read().ok()?.get(&id).cloned();
    let connection = active()
        .filter(|connection| connection.projects.contains(&before.project))
        .ok_or_else(unavailable)?;
    let job = Query {
        connection_id: id.clone(),
        project: before.project.clone(),
        action,
    };
    let (reply, receive) = oneshot::channel();
    connection
        .desktop
        .try_send((job, reply))
        .map_err(|_| retry())?;
    let answer = receive.await.map_err(|_| retry())?;
    // Expiration withdraws the registration immediately after sending this
    // refusal. No account or mail data is returned on this path.
    if matches!(answer, Answer::Unavailable) {
        return Err(unavailable());
    }
    if caller(state, peer, &body.session).await != Some(before)
        || !state.is_mutation_authority()
        || !active().is_some_and(|now| Arc::ptr_eq(&now, &connection))
    {
        return Err(retry());
    }
    let mut result = json!({"schemaVersion":1, "account":connection.account, "connectionId":id});
    match (name, answer) {
        (_, Answer::TooLong) => return Err(too_long()),
        (OPERATION, Answer::Messages(messages)) if !messages.is_empty() => {
            if !messages_fit(&messages) {
                return Err(too_long());
            }
            result["threadId"] = request.body["threadId"].clone();
            result["messages"] = json!(messages);
        }
        (SEARCH, Answer::Threads(items)) if items.iter().all(|item| thread_id(&item.id)) => {
            if items.len() > MAX_THREADS
                || items.iter().any(|item| {
                    item.subject.len() > MAX_HEADER_BYTES
                        || item.sender.len() > MAX_HEADER_BYTES
                        || item.date.len() > MAX_HEADER_BYTES
                })
            {
                return Err(too_long());
            }
            result["threads"] = json!(items);
        }
        _ => return Err(retry()),
    }
    Ok(result)
}
