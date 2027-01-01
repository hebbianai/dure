//! Project-scoped calls through the installed MCP bridge. Only the signed
//! desktop can grant access and decide a write. No agent request can install
//! a connection, pass a URL or choose an upstream method.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use dure_app::app_sign_in::{
    ConnectionIdV1,
    relay::{
        ActionV1 as Action, AnswerV1 as Answer, CUSTOM_CAPABILITY, ISSUES_CAPABILITY,
        MAX_HEADER_BYTES, MAX_QUERY_BYTES, MAX_THREADS, ProjectV1 as Project, QueryV1 as Query,
        ServiceV1 as Service, WITHDRAW_CAPABILITY, WRITE_CAPABILITY, WriteCallerV1, WriteCheckV1,
        issues_fit, messages_fit, tool_result_fit, tools_fit, valid_issue_id, valid_search,
        valid_tool_arguments, valid_tool_name,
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
pub(super) mod server;
pub(super) use dure_app::app_sign_in::relay::CHECK_WRITE;
pub(super) use relay::{register, signed_desktop};

const LIST: &str = "apps.list";
const SEARCH: &str = "apps.search";
const LIST_TOOLS: &str = "apps.list_tools";
const CALL_TOOL: &str = "apps.call_tool";
const LIST_WRITES: &str = "apps.list_writes";
const REQUEST_WRITE: &str = "apps.request_write";
const WITHDRAW_WRITE: &str = "apps.withdraw_write";
const FINISH_WRITE: &str = "apps.finish_write";
const GET_ISSUE: &str = "apps.get_issue";
const SEARCH_ISSUES: &str = "apps.search_issues";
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
    pub service: Service,
    pub account: String,
    pub projects: BTreeSet<Project>,
    pub desktop: mpsc::Sender<Job>,
    pub writer: Option<dure_backend_client::peer::Program>,
    pub withdrawals: bool,
}

pub(super) const OPERATIONS: [&str; 12] = [
    OPERATION,
    LIST,
    SEARCH,
    GET_ISSUE,
    SEARCH_ISSUES,
    LIST_TOOLS,
    CALL_TOOL,
    LIST_WRITES,
    REQUEST_WRITE,
    FINISH_WRITE,
    WITHDRAW_WRITE,
    CHECK_WRITE,
];

pub(super) fn operation(name: &str) -> bool {
    OPERATIONS.contains(&name)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    session: AgentSpawnParentV1,
    connection_id: Option<ConnectionIdV1>,
    thread_id: Option<String>,
    issue_id: Option<String>,
    query: Option<String>,
    tool: Option<String>,
    arguments: Option<Value>,
    ticket: Option<String>,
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

// About asks for a project, never for accounts or an app call. Only the
// desktop can match it to a grant, including one awaiting a new sign-in.
pub(super) const PROJECT: &str = "apps.project.v1";

pub(super) async fn terminal_project(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Target {
        schema_version: u16,
        agent_id: AgentIdV1,
        session: AgentSpawnParentV1,
    }
    let target = Target::deserialize(body).map_err(|_| unavailable())?;
    let agent = target.agent_id;
    if target.schema_version != 1
        || !private_by_construction(FEATURES)
        || !matches!(current_binding(state, &agent).await, CurrentBinding::Terminal(bound) if bound == target.session)
    {
        return Err(unavailable());
    }
    let record = state
        .store
        .agent(&agent)
        .await
        .ok()
        .flatten()
        .ok_or_else(unavailable)?;
    let workspace = state
        .store
        .workspace(&record.workspace_id)
        .await
        .ok()
        .flatten()
        .ok_or_else(unavailable)?;
    let project = project_of(state, &agent, &workspace)
        .await
        .ok_or_else(unavailable)?;
    Ok(json!({"schemaVersion":1, "project":project}))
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
    BackendDispatchError::retry_same("backend_busy", "app is busy or temporarily unavailable")
}

fn too_long() -> BackendDispatchError {
    BackendDispatchError::terminal("message_too_large")
}

fn valid_ticket(ticket: &str) -> bool {
    ticket.len() == 32
        && ticket
            .bytes()
            .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// Only the same signed desktop can ask at the press. Recheck the original
/// session root and project just as on the agent's connection. This check
/// never creates a permission or sends a service request.
pub(super) async fn check_write(
    state: &ServiceState,
    desktop: Option<&dure_backend_client::peer::Program>,
    request: BackendRequest,
) -> Result<Value, BackendDispatchError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Check {
        schema_version: u16,
        caller: WriteCallerV1,
        #[serde(default)]
        check: WriteCheckV1,
        project: Project,
        connection_id: ConnectionIdV1,
    }

    let desktop = desktop.ok_or_else(unavailable)?;
    if request.expected.scope_id.as_ref() != Some(&state.scope_id)
        || !request
            .expected
            .required_capabilities
            .iter()
            .any(|cap| cap == WRITE_CAPABILITY)
    {
        return Err(unavailable());
    }
    let check: Check = serde_json::from_value(request.body).map_err(|_| unavailable())?;
    if check.schema_version != 1 {
        return Err(unavailable());
    }
    let authorize = |closed| {
        if !state.is_mutation_authority() {
            return Err(unavailable());
        }
        let connections = state.mail.read().map_err(|_| unavailable())?;
        let row = connections.get(&check.connection_id);
        let belongs =
            |c: &Connection| c.service == Service::Custom && c.writer.as_ref() == Some(desktop);
        if closed {
            // The original grant may be gone. This fixed notice cannot authorize a call.
            if row.is_some_and(|c| !belongs(c))
                || connections
                    .values()
                    .filter_map(|c| c.writer.as_ref())
                    .any(|writer| writer != desktop)
            {
                return Err(unavailable());
            }
        } else if !row.is_some_and(|c| belongs(c) && c.projects.contains(&check.project)) {
            return Err(unavailable());
        }
        Ok(())
    };
    let current = check_session(
        state,
        &check.caller,
        &check.project,
        &check.check,
        authorize,
    )
    .await?;
    let mut reply = json!({"schemaVersion":1});
    match check.check {
        WriteCheckV1::Waiting => reply["ended"] = json!(!current),
        WriteCheckV1::Current => reply["current"] = json!(current),
        _ => reply["notified"] = json!(current),
    }
    Ok(reply)
}

// A server looks up the original caller on its own stream. A local desktop
// supplies the owner under its program proof. Both recheck the same session.
async fn check_session(
    state: &ServiceState,
    owner: &WriteCallerV1,
    project: &Project,
    check: &WriteCheckV1,
    authorize: impl Fn(bool) -> Result<(), BackendDispatchError>,
) -> Result<bool, BackendDispatchError> {
    let root = ProcessDescriptor {
        process_id: owner.pid,
        start_marker: owner.start_marker.clone(),
    };
    if matches!(check, WriteCheckV1::Waiting) {
        authorize(false)?;
        // A timeout or an unreadable host is not an exit.
        let ended = match current_binding(state, &owner.agent).await {
            CurrentBinding::Chat => true,
            CurrentBinding::Terminal(bound) if bound != owner.session => true,
            _ => {
                crate::agent_process::session_root(state, &owner.agent)
                    .await
                    .is_ok_and(|now| now != root)
                    || crate::agent_inbox::inspect(state, &owner.session)
                        .await
                        .is_ok_and(|session| session.lifecycle == "exited")
            }
        };
        return Ok(!ended);
    }
    let closed = matches!(check, WriteCheckV1::Closed(_));
    let wake = if let WriteCheckV1::Answered(id) | WriteCheckV1::Closed(id) = check {
        use crate::{agent_inbox::AgentInbox, child_result_delivery::ChildParent};
        if !valid_ticket(id) {
            return Err(unavailable());
        }
        let recipient = ChildParent::Session(owner.session.clone());
        Some((
            AgentInbox::of(state, &recipient)
                .await?
                .ok_or_else(unavailable)?,
            id,
        ))
    } else {
        let session = crate::agent_inbox::inspect(state, &owner.session).await?;
        if session.lifecycle == "exited" || session.health != "healthy" {
            return Err(unavailable());
        }
        None
    };
    let peer = personal_secret::Peer(root.clone());
    let current = caller(state, &peer, &owner.session)
        .await
        .ok_or_else(unavailable)?;
    if current.agent != owner.agent || current.root != root || &current.project != project {
        return Err(unavailable());
    }
    if let Some((inbox, id)) = wake {
        use crate::agent_inbox::{Hearing, InboxMessage, InboxMessageIds};
        authorize(closed)?;
        let (title, markdown) = if closed {
            (
                "Work closed your app request.",
                "Nothing was sent. List the apps again before a new request.",
            )
        } else {
            (
                "Work answered your app request",
                "If the request is still pending, use apps_write result with your original ticket. Do not repeat the action.",
            )
        };
        // No ticket, approval ID, service text or result belongs in the inbox.
        inbox
            .deliver(
                state,
                InboxMessage {
                    ids: InboxMessageIds {
                        interaction_id: format!("apps-answer-{id}"),
                        input_id: format!("apps-answer-{id}"),
                    },
                    title: title.into(),
                    markdown: markdown.into(),
                    from: None,
                    hearing: Hearing::NextStep,
                    chat_notice: None,
                },
            )
            .await?;
        return Ok(true);
    }
    authorize(false)?;
    Ok(true)
}

pub(super) async fn dispatch(
    state: &ServiceState,
    peer: Option<&personal_secret::Peer>,
    request: BackendRequest,
) -> Result<Value, BackendDispatchError> {
    // Keep the original JSON guarded across all awaits, including cancellation.
    let payload = dure_backend_client::Wiped::new(request.body);
    let peer = peer.ok_or_else(retry)?;
    let name = request.operation.as_str();
    let capability = match name {
        LIST => "apps.list.v1",
        SEARCH => "apps.search.v1",
        OPERATION => CAPABILITY,
        GET_ISSUE | SEARCH_ISSUES => ISSUES_CAPABILITY,
        LIST_TOOLS | CALL_TOOL => CUSTOM_CAPABILITY,
        LIST_WRITES | REQUEST_WRITE | FINISH_WRITE => WRITE_CAPABILITY,
        WITHDRAW_WRITE => WITHDRAW_CAPABILITY,
        _ => return Err(retry()),
    };
    let requested = |capability: &str| {
        request
            .expected
            .required_capabilities
            .iter()
            .any(|cap| cap == capability)
    };
    if !requested(capability)
        || payload
            .0
            .as_object()
            .is_none_or(|body| body.values().any(Value::is_null))
    {
        return Err(retry());
    }
    let body: Request = Request::deserialize(&payload.0).map_err(|_| retry())?;
    if body.schema_version != 1 || !state.is_mutation_authority() {
        return Err(retry());
    }
    if (!matches!(name, CALL_TOOL | REQUEST_WRITE)
        && (body.tool.is_some() || body.arguments.is_some()))
        || matches!(name, FINISH_WRITE | WITHDRAW_WRITE) != body.ticket.is_some()
    {
        return Err(retry());
    }
    let before = caller(state, peer, &body.session).await.ok_or_else(retry)?;
    let remote = requested(dure_backend_client::SERVER_APPS);
    let write_caller = || WriteCallerV1 {
        agent: before.agent.clone(),
        session: body.session.clone(),
        pid: before.root.process_id,
        start_marker: before.root.start_marker.clone(),
    };
    let (id, action) = match (
        name,
        body.connection_id,
        body.thread_id,
        body.issue_id,
        body.query,
    ) {
        (LIST, None, None, None, None) => {
            // A mail-only bridge would present an issue tracker as a mailbox.
            let issues = requested(ISSUES_CAPABILITY);
            let custom = requested(CUSTOM_CAPABILITY);
            let apps = state.mail.read().map_err(|_| retry())?;
            let mut connections = apps
                .iter()
                .filter(|(_, c)| {
                    c.projects.contains(&before.project)
                        && match c.service {
                            Service::Mail => true,
                            Service::Issues => issues,
                            Service::Custom => custom,
                        }
                })
                .map(|(id, c)| {
                    let mut row = json!({"connectionId":id, "account":c.account});
                    if issues || custom {
                        row["service"] = json!(c.service);
                    }
                    if c.service == Service::Custom
                        && c.writer.is_some()
                        && requested(WRITE_CAPABILITY)
                    {
                        row["writeRequests"] = json!(true);
                    }
                    row
                })
                .collect::<Vec<_>>();
            if remote {
                state.server_apps.list(
                    &before.project,
                    issues,
                    custom,
                    requested(WRITE_CAPABILITY),
                    &mut connections,
                )?;
                if connections.is_empty()
                    && let Some(name) = state.server_apps.offline(&before.project, None)
                {
                    return Ok(json!({"schemaVersion":1,"disconnected":name}));
                }
            }
            return Ok(json!({"schemaVersion":1, "connections":connections}));
        }
        (LIST_TOOLS, Some(id), None, None, None) => (id, Action::ListTools),
        (LIST_WRITES, Some(id), None, None, None) => (id, Action::ListWrites),
        (FINISH_WRITE | WITHDRAW_WRITE, Some(id), None, None, None) => {
            let ticket = body.ticket.filter(|s| valid_ticket(s)).ok_or_else(retry)?;
            let caller = write_caller();
            let action = if name == WITHDRAW_WRITE {
                Action::WithdrawWrite { caller, ticket }
            } else {
                Action::FinishWrite { caller, ticket }
            };
            (id, action)
        }
        (CALL_TOOL | REQUEST_WRITE, Some(id), None, None, None) => {
            let tool = body.tool.filter(|s| valid_tool_name(s)).ok_or_else(retry)?;
            let arguments = body
                .arguments
                .filter(valid_tool_arguments)
                .ok_or_else(retry)?;
            let action = if name == REQUEST_WRITE {
                Action::RequestWrite {
                    caller: write_caller(),
                    tool,
                    arguments,
                }
            } else {
                Action::CallTool { tool, arguments }
            };
            (id, action)
        }
        (SEARCH, Some(id), None, None, Some(query)) if valid_search(&query) => {
            (id, Action::Search(query))
        }
        (OPERATION, Some(id), Some(thread), None, None) if thread_id(&thread) => {
            (id, Action::Read(thread))
        }
        (SEARCH_ISSUES, Some(id), None, None, Some(query)) if valid_search(&query) => {
            (id, Action::SearchIssues(query))
        }
        (GET_ISSUE, Some(id), None, Some(issue), None) if valid_issue_id(&issue) => {
            (id, Action::GetIssue(issue))
        }
        _ => return Err(retry()),
    };
    let active = || server::Route::find(state, &id, remote);
    let Some(connection) = active() else {
        if remote && let Some(computer) = state.server_apps.offline(&before.project, Some(&id)) {
            return Ok(json!({"schemaVersion":1,"disconnected":computer}));
        }
        return Err(unavailable());
    };
    if !connection.permits(&before.project, action.service(), capability) {
        return Err(unavailable());
    }
    let job = Query {
        connection_id: id.clone(),
        project: before.project.clone(),
        action,
    };
    // Refuse an oversized job before it can tear down the shared stream.
    dure_backend_client::WipedBytes::encode(&job, MAX_QUERY_BYTES).map_err(|_| too_long())?;
    let (reply, receive) = oneshot::channel();
    connection.send(job, reply, write_caller())?;
    // A lost reply can leave a card in Work. Never tell a caller it can
    // safely repeat that request once it has reached the desktop.
    let lost = || {
        if matches!(name, REQUEST_WRITE | FINISH_WRITE | WITHDRAW_WRITE) {
            BackendDispatchError::terminal("backend_operation_failed")
        } else {
            retry()
        }
    };
    let answer = receive.await.map_err(|_| lost())?;
    // Expiration withdraws the registration immediately after sending this
    // refusal. No account or mail data is returned on this path.
    if matches!(answer, Answer::Unavailable) {
        return Err(unavailable());
    }
    // An expired sign-in removes the registration immediately. Report only
    // the refusal, without any account label or service data.
    if matches!(name, REQUEST_WRITE | FINISH_WRITE) && matches!(answer, Answer::Reconnect) {
        if !state.is_mutation_authority()
            || caller(state, peer, &body.session).await != Some(before)
        {
            return Err(lost());
        }
        return Ok(json!({"schemaVersion":1,"connectionId":id,"status":"reconnect"}));
    }
    if caller(state, peer, &body.session).await != Some(before)
        || !state.is_mutation_authority()
        || !active().is_some_and(|now| now.same(&connection))
    {
        return Err(lost());
    }
    let mut result = json!({"schemaVersion":1, "account":connection.account(), "connectionId":id});
    match (name, answer) {
        (LIST_TOOLS | LIST_WRITES, Answer::Tools(tools)) if tools_fit(&tools) => {
            result["tools"] = json!(tools);
        }
        (REQUEST_WRITE | FINISH_WRITE, Answer::Pending(ticket))
            if valid_ticket(&ticket)
                && (name == REQUEST_WRITE || payload.0["ticket"] == ticket) =>
        {
            result["pending"] = json!(ticket);
        }
        (
            REQUEST_WRITE | FINISH_WRITE,
            status @ (Answer::Declined
            | Answer::NoAccess
            | Answer::Reconnect
            | Answer::Uncertain
            | Answer::Changed),
        ) => {
            result["status"] = json!(status);
        }
        (WITHDRAW_WRITE, Answer::Withdrawn) => result["status"] = json!("withdrawn"),
        (FINISH_WRITE, Answer::Refused(reason)) if tool_result_fit(&reason) => {
            result["status"] = json!("refused");
            result["reason"] = json!(reason.text);
        }
        (CALL_TOOL | FINISH_WRITE, Answer::ToolResult(output)) if tool_result_fit(&output) => {
            result["toolResult"] = json!(output);
        }
        (_, Answer::TooLong) => return Err(too_long()),
        (GET_ISSUE | SEARCH_ISSUES, Answer::Issues(issues)) if issues_fit(&issues) => {
            match (name, issues.as_slice()) {
                (GET_ISSUE, [issue])
                    if payload.0["issueId"]
                        .as_str()
                        .is_some_and(|id| id.eq_ignore_ascii_case(&issue.id)) => {}
                (SEARCH_ISSUES, _) if issues.iter().all(|issue| issue.text.is_empty()) => {}
                _ => return Err(retry()),
            }
            result["issues"] = json!(issues);
        }
        (OPERATION, Answer::Messages(messages)) if !messages.is_empty() => {
            if !messages_fit(&messages) {
                return Err(too_long());
            }
            result["threadId"] = payload.0["threadId"].clone();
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
        (_, Answer::Retry) => return Err(retry()),
        _ => return Err(lost()),
    }
    Ok(result)
}
