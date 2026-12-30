//! Each Agent's one manager link (#1288). The link is the person's choice
//! when one was recorded (the Work view's Move under, `dure runs parent`),
//! otherwise the parent the Agent's Run recorded ([`agent_spawn_parents`]).
//! The backend owns both facts, so a choice holds while the app is closed
//! and every client reads the same link.
//!
//! - `agent_manager.links` reads each Agent's facts: its recorded choice and
//!   its Run parent. Clients build their view from them. Beside the links it
//!   says what each Agent is called (#1978), as clients follow both alike.
//! - `agent_manager.choose` records a choice for several Agents at once:
//!   under an Agent, at the top level, or back under the Run parent
//!   (`{ "runParent": true }`). Like a Run parent, the manager is another
//!   Agent of the same backend, never one of them or below one of them. Which agents a person is offered (the
//!   Work view's same-project rule) is the client's choice: this backend's
//!   projects for app-launched Agents follow their runtime workspaces, not
//!   the app's projects.
//! - `agent_manager.changes.subscribe` names the Agents whose choice, name or
//!   policy for what their parent is told changed, so a client that did not make the change reads them again.
//!
//! Asked with `profileId`, the first two are about the Agents of the server
//! that profile reaches, and answer only with this computer's own agents as
//! their managers ([`client_link::servers`]): one that started the Agent
//! there, or one a person put it under. `{ "runParent": true }` then takes it
//! out from under the latter. No loop is possible, as an Agent here is never
//! under one of a server.
//!
//! A link carries no authority: who may act on an Agent still comes from
//! ownership and grants, never from who manages it.
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::Arc;

use crate::caller_agent_claim::CallerAgentClaimV1;
use dure_app::{
    AGENT_MANAGER_CHOICE_SCHEMA_VERSION_V1, AgentIdV1, AgentManagerChoiceRecordV1,
    AgentManagerChoiceV1, DomainStore,
};
use dure_app_sqlite::{NoticeMove, SqliteDomainStore};

mod notices;
use dure_backend_client::local_stream::LocalStream;
pub(crate) use notices::{caller, can_receive, entrusted, receiving};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::time::{Duration, Instant, sleep, timeout_at};

use crate::agent_change_feed::{self, AgentChangeTopic};
use crate::agent_spawn_parents::{self, RunParent, RunParents};
use crate::{BackendDispatchError, BackendRequest, ServiceState, agent_name, client_link, now_ms};

// Listing uses `agent_manager.v1`, a server listing `agent_manager.servers.v1`,
// and an explicit caller requires `agent_manager.notices.v1`.
pub(crate) const LINKS_OPERATION: &str = "agent_manager.links";
pub(crate) const CHOOSE_OPERATION: &str = "agent_manager.choose";
pub const SUBSCRIBE_OPERATION: &str = "agent_manager.changes.subscribe";
/// How far a manager's own managers are followed when checking for a loop;
/// a longer chain is refused rather than followed.
const MAX_MANAGER_DEPTH: usize = 256;

/// The backend's manager choice announcements.
pub(crate) fn changes_topic() -> AgentChangeTopic {
    AgentChangeTopic::new(
        "agent_manager.changes",
        "agent_manager_changes_request_invalid",
        "agent_manager_changes_closed",
    )
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
) -> io::Result<()> {
    agent_change_feed::handle_subscription(state, reader, request, |state| {
        &state.agent_manager_changes
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LinksBodyV1 {
    schema_version: u16,
    #[serde(default)]
    profile_id: Option<String>,
    agent_ids: Vec<AgentIdV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChooseBodyV1 {
    schema_version: u16,
    #[serde(default)]
    profile_id: Option<String>,
    agent_ids: Vec<AgentIdV1>,
    manager_choice: AgentManagerChoiceV1,
    #[serde(default)]
    caller: Option<CallerAgentClaimV1>,
}

fn unavailable() -> BackendDispatchError {
    BackendDispatchError::from("agent_manager_unavailable")
}

fn request_invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_manager_request_invalid")
}

/// The Agents a request names, each once in the order named. Another
/// schema, no Agent, or more than one read answers is not a request.
fn requested(
    schema_version: u16,
    agent_ids: Vec<AgentIdV1>,
) -> Result<Vec<AgentIdV1>, BackendDispatchError> {
    let mut seen = BTreeSet::new();
    let agent_ids: Vec<_> = agent_ids
        .into_iter()
        .filter(|agent_id| seen.insert(agent_id.clone()))
        .collect();
    if schema_version != AGENT_MANAGER_CHOICE_SCHEMA_VERSION_V1
        || agent_ids.is_empty()
        || agent_ids.len() > agent_spawn_parents::MAX_AGENTS
    {
        return Err(request_invalid());
    }
    Ok(agent_ids)
}

/// The recorded choice of each of these Agents of this backend that has one.
async fn own_choices(
    state: &ServiceState,
    agent_ids: &[AgentIdV1],
) -> Result<BTreeMap<AgentIdV1, AgentManagerChoiceV1>, BackendDispatchError> {
    Ok(state
        .store
        .agent_manager_choices(agent_ids)
        .await
        .map_err(|_| unavailable())?
        .into_iter()
        .map(|record| (record.agent_id, record.manager_choice))
        .collect())
}

/// Each requested Agent's manager facts. An Agent with neither a choice nor
/// a Run parent is left out; one whose Run record can't be read now is
/// listed only in `unread`, so its facts are asked again whole. `names` is
/// what each Agent this backend knows is called, null for one nobody named,
/// and `scheduleNames` the schedule that began its Run, for those one did.
/// `leadsNotTold` lists the Agents whose Run tells its parent nothing, if any
/// does (#4149): of a server's Agents, those whose reports don't reach this
/// computer. Clients that predate them read past all three. A server's own
/// backend says the names of its Agents, so they are left out for those.
pub(crate) async fn links(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: LinksBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    let agent_ids = requested(body.schema_version, body.agent_ids)?;
    let mut routes = BTreeMap::new();
    let (
        choices,
        RunParents {
            parents,
            unread,
            names,
            scheduled,
            leads_not_told,
        },
    ) = match &body.profile_id {
        Some(profile_id) => client_link::servers::managers(state, profile_id, &agent_ids).await?,
        None => (
            {
                let (choices, parents) = state
                    .store
                    .manager_links(&agent_ids)
                    .await
                    .map_err(|_| unavailable())?;
                routes = parents;
                choices
                    .into_iter()
                    .map(|r| (r.agent_id, r.manager_choice))
                    .collect()
            },
            agent_spawn_parents::run_parents(&state.store, agent_ids.iter().cloned())
                .await
                .map_err(|_| unavailable())?,
        ),
    };
    let links: Vec<Value> = agent_ids
        .iter()
        .filter(|agent_id| !unread.contains(agent_id))
        .filter_map(|agent_id| {
            let mut link = json!({ "agentId": agent_id });
            if let Some((_, parent)) = parents.iter().find(|(child, _)| child == agent_id) {
                link["runParent"] = parent.to_json();
            }
            if let Some(choice) = choices.get(agent_id) {
                link["managerChoice"] = json!(choice);
            }
            (link.as_object()?.len() > 1).then_some(link)
        })
        .collect();
    let mut result = json!({ "schemaVersion": 1, "links": links, "unread": unread });
    if body.profile_id.is_none() {
        // Keep the override outside the strict per-link records. Older
        // clients still get their original Run parent and listing.
        let overrides: BTreeMap<_, _> = agent_ids
            .iter()
            .filter(|id| !unread.contains(id))
            .filter_map(|id| routes.get(id).map(|to| (id, to)))
            .collect();
        if !overrides.is_empty() {
            result["noticeParents"] = json!(overrides);
        }
        let mut names = agent_name::called(&state.store, &agent_ids, names)
            .await
            .map_err(|_| unavailable())?;
        names.retain(|agent_id, _| !unread.contains(agent_id));
        result["names"] = json!(names);
        let schedules = agent_name::schedules(&state.store, scheduled)
            .await
            .map_err(|_| unavailable())?;
        if !schedules.is_empty() {
            result["scheduleNames"] = json!(schedules);
        }
    }
    if !leads_not_told.is_empty() {
        result["leadsNotTold"] = json!(leads_not_told);
    }
    Ok(result)
}

/// Who manages an Agent, as a list row names it: another Agent, or the
/// plain shell Session its Run started from when no Agent was recorded on
/// that Session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RowManager {
    Agent(AgentIdV1),
    Session(String),
}

impl RowManager {
    fn agent(self) -> Option<AgentIdV1> {
        match self {
            Self::Agent(agent_id) => Some(agent_id),
            Self::Session(_) => None,
        }
    }
}

impl From<RunParent> for RowManager {
    fn from(parent: RunParent) -> Self {
        match parent {
            RunParent::Agent(agent_id)
            | RunParent::Session {
                lead: Some(agent_id),
                ..
            } => Self::Agent(agent_id),
            RunParent::Session {
                session,
                lead: None,
            } => Self::Session(session.session_id),
        }
    }
}

/// The parent an Agent's Run recorded, if any.
pub(super) async fn run_parent(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<Option<RunParent>, BackendDispatchError> {
    let RunParents {
        parents, unread, ..
    } = agent_spawn_parents::run_parents(store, [agent_id.clone()])
        .await
        .map_err(|_| unavailable())?;
    if !unread.is_empty() {
        return Err(unavailable());
    }
    Ok(parents.into_iter().next().map(|(_, parent)| parent))
}

/// The manager `choice` gives `agent_id`, as its row names it.
async fn chosen_row_manager(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
    choice: &AgentManagerChoiceV1,
) -> Result<Option<RowManager>, BackendDispatchError> {
    match choice {
        AgentManagerChoiceV1::Agent(manager) => Ok(Some(RowManager::Agent(manager.clone()))),
        AgentManagerChoiceV1::TopLevel => Ok(None),
        AgentManagerChoiceV1::RunParent => {
            Ok(run_parent(store, agent_id).await?.map(RowManager::from))
        }
    }
}

/// The manager `choice` gives `agent_id`.
async fn chosen_manager(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
    choice: &AgentManagerChoiceV1,
) -> Result<Option<AgentIdV1>, BackendDispatchError> {
    Ok(chosen_row_manager(store, agent_id, choice)
        .await?
        .and_then(RowManager::agent))
}

/// Who manages `agent_id` now, as its row names it: [`manager_of`]'s Agent,
/// or the plain shell its Run started from.
pub(crate) async fn row_manager_of(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<Option<RowManager>, BackendDispatchError> {
    let choice = store
        .agent_manager_choices(std::slice::from_ref(agent_id))
        .await
        .map_err(|_| unavailable())?
        .pop()
        .map_or(AgentManagerChoiceV1::RunParent, |record| {
            record.manager_choice
        });
    chosen_row_manager(store, agent_id, &choice).await
}

/// The Agent that manages `agent_id` now: its recorded choice, otherwise the
/// Agent its Run parent names. The one rule every backend reader follows.
pub(crate) async fn manager_of(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentIdV1>, BackendDispatchError> {
    Ok(row_manager_of(store, agent_id)
        .await?
        .and_then(RowManager::agent))
}

/// Refuses with `missing` an Agent this backend has no record of.
async fn known(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
    missing: &'static str,
) -> Result<(), BackendDispatchError> {
    store
        .agent(agent_id)
        .await
        .map_err(|_| unavailable())?
        .map(|_| ())
        .ok_or_else(|| BackendDispatchError::terminal(missing))
}

/// Whether this choice can place these Agents, and why not when it can't:
/// each Agent and a named manager must be this backend's, the manager is
/// never one of them, and no Agent may end up below itself. Every Agent
/// this backend knows can go to the top level. The caller holds the choice
/// lock, so no other choice changes the links while they are followed.
async fn check_choice(
    store: &SqliteDomainStore,
    agent_ids: &[AgentIdV1],
    choice: &AgentManagerChoiceV1,
) -> Result<(), BackendDispatchError> {
    for agent_id in agent_ids {
        known(store, agent_id, "agent_manager_agent_not_found").await?;
    }
    if let Some(manager) = choice.manager() {
        if agent_ids.contains(manager) {
            return Err(BackendDispatchError::terminal(
                "agent_manager_manager_is_moving",
            ));
        }
        known(store, manager, "agent_manager_manager_not_found").await?;
    }
    let mut moved = BTreeMap::new();
    for agent_id in agent_ids {
        moved.insert(
            agent_id.clone(),
            chosen_manager(store, agent_id, choice).await?,
        );
    }
    // Each moved Agent's managers, followed up through what this choice
    // gives them: coming back to the Agent would close a loop. A loop
    // recorded before that doesn't pass the Agent ends the walk.
    for start in agent_ids {
        let mut seen = BTreeSet::from([start.clone()]);
        let mut above = moved[start].clone();
        while let Some(current) = above {
            if current == *start {
                return Err(BackendDispatchError::terminal(
                    "agent_manager_manager_below",
                ));
            }
            if !seen.insert(current.clone()) {
                break;
            }
            if seen.len() > MAX_MANAGER_DEPTH {
                return Err(BackendDispatchError::terminal(
                    "agent_manager_chain_too_long",
                ));
            }
            above = match moved.get(&current) {
                Some(manager) => manager.clone(),
                None => manager_of(store, &current).await?,
            };
        }
    }
    Ok(())
}

/// Records `choice` for these Agents of this backend, and says whose it
/// changed. The caller holds the choice lock.
async fn choose_own(
    state: &ServiceState,
    agent_ids: &[AgentIdV1],
    choice: &AgentManagerChoiceV1,
    moves: &[NoticeMove],
    hand_off: Option<(&AgentIdV1, &str)>,
) -> Result<Vec<bool>, BackendDispatchError> {
    let earlier = own_choices(state, agent_ids).await?;
    let changed: Vec<bool> = agent_ids
        .iter()
        .map(|agent_id| {
            earlier.get(agent_id) != Some(choice) || moves.iter().any(|m| &m.child == agent_id)
        })
        .collect();
    let updated_at_ms =
        now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
    let records: Vec<AgentManagerChoiceRecordV1> = agent_ids
        .iter()
        .zip(&changed)
        .filter(|(_, changed)| **changed)
        .map(|(agent_id, _)| AgentManagerChoiceRecordV1 {
            schema_version: AGENT_MANAGER_CHOICE_SCHEMA_VERSION_V1,
            agent_id: agent_id.clone(),
            manager_choice: choice.clone(),
            updated_at_ms,
        })
        .collect();
    if !records.is_empty() {
        let changed = state
            .store
            .put_agent_manager_move(&records, moves, hand_off)
            .await
            .map_err(|error| match error {
                dure_app::DomainStoreErrorV1::IdentityConflict {
                    entity: "child_steer",
                    id,
                    ..
                } => {
                    let mut error = BackendDispatchError::from("agent_manager_steer_pending");
                    error.details = moves
                        .iter()
                        .find(|m| m.run.as_str() == id)
                        .map(|m| json!({"workerId":m.child,"parentId":m.previous}));
                    error
                }
                _ => unavailable(),
            })?;
        for session in changed {
            state
                .agent_conversations
                .announce_queue_change(&session)
                .await;
        }
    }
    Ok(changed)
}

// Leave time for the caller to receive the answer. A queued writer
// also keeps new readers (including Chat Stop) behind it.
const MOVE_WAIT: Duration = Duration::from_secs(4);

async fn retry_move<T, F: Future<Output = Result<T, BackendDispatchError>>>(
    state: &ServiceState,
    deadline: Instant,
    mut attempt: impl FnMut() -> F,
) -> Result<T, BackendDispatchError> {
    let pending = || BackendDispatchError::from("agent_manager_steer_pending");
    loop {
        // Check both graphs and commit under the same guard. A timeout
        // cancels only acquisition, never a transaction already started.
        let guard = timeout_at(deadline, state.agent_manager_lock.write())
            .await
            .map_err(|_| pending())?;
        let result = attempt().await;
        drop(guard);
        if !matches!(&result, Err(e) if e.code == "agent_manager_steer_pending")
            || Instant::now() >= deadline
        {
            return result;
        }
        sleep(Duration::from_millis(50)).await;
    }
}

/// Records where a person put these Agents, all in one change, and names
/// each Agent whose choice changed to the clients that show it.
pub(crate) async fn choose(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let mut result = retry_move(state, Instant::now() + MOVE_WAIT, || {
        choose_once(state, body)
    })
    .await;
    // Resolve names only after the last retry. A lock timeout has no
    // individual steer, so name the first worker in the request.
    if let Err(error) = &mut result
        && error.code == "agent_manager_steer_pending"
    {
        let details = error.details.take().unwrap_or_default();
        let id = details.get("workerId").unwrap_or(&body["agentIds"][0]);
        if let Ok(child) = serde_json::from_value::<AgentIdV1>(id.clone()) {
            let parent = match serde_json::from_value(details["parentId"].clone()) {
                Ok(parent) => Some(parent),
                Err(_) => notices::receiving(&state.store, &child)
                    .await
                    .ok()
                    .flatten(),
            };
            if let Some(parent) = parent {
                error.details = notices::refusal_details(&state.store, &child, &parent).await;
            }
        }
    }
    result
}

async fn choose_once(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    // Missing means an older listing-only client. Explicit null is a person.
    let route = body.get("caller").is_some();
    let body: ChooseBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    let agent_ids = requested(body.schema_version, body.agent_ids)?;
    let choice = body.manager_choice;
    let mut plan = notices::Plan::default();
    let changed = match &body.profile_id {
        Some(_) if route => {
            return Err(BackendDispatchError::terminal("agent_manager_client_link"));
        }
        Some(profile_id) => {
            let manager = match &choice {
                AgentManagerChoiceV1::Agent(manager) => {
                    known(&state.store, manager, "agent_manager_manager_not_found").await?;
                    Some(manager)
                }
                AgentManagerChoiceV1::RunParent => None,
                // The server keeps that one.
                AgentManagerChoiceV1::TopLevel => return Err(request_invalid()),
            };
            let (changed, parents) =
                client_link::servers::put_under(state, profile_id, &agent_ids, manager).await?;
            for (worker, recipient) in parents {
                if let Some(parent) = recipient {
                    plan.retained.insert(worker, parent);
                } else {
                    plan.listing_only.push(worker);
                }
            }
            changed
        }
        None => {
            check_choice(&state.store, &agent_ids, &choice).await?;
            if route {
                let caller = notices::caller(state, body.caller.as_ref()).await?;
                plan = notices::plan(state, &agent_ids, &choice, caller.as_ref()).await?;
            } else {
                notices::listing_recipients(state, &agent_ids, &mut plan).await;
            }
            choose_own(state, &agent_ids, &choice, &plan.moves, None).await?
        }
    };
    for (agent_id, _) in agent_ids
        .iter()
        .zip(&changed)
        .filter(|(_, changed)| **changed)
    {
        state.agent_manager_changes.announce(agent_id);
        if body.profile_id.is_none() {
            state.compactions.queue_changed(agent_id);
        }
    }
    let mut answer = json!({
        "schemaVersion": 1,
        "managerChoice": choice,
        "agents": agent_ids
            .iter()
            .zip(changed)
            .map(|(agent_id, changed)| json!({ "agentId": agent_id, "changed": changed }))
            .collect::<Vec<_>>(),
    });
    if !plan.listing_only.is_empty() {
        answer["listingOnly"] = json!(plan.listing_only);
    }
    if !plan.unchanged_results.is_empty() {
        answer["unchangedResults"] = json!(plan.unchanged_results);
    }
    if !plan.quiet.is_empty() {
        answer["leadsNotTold"] = json!(plan.quiet);
    }
    if !route {
        for parent in plan.retained.values() {
            if !plan.names.contains_key(parent) {
                plan.names.insert(
                    parent.clone(),
                    notices::name(&state.store, parent).await.ok(),
                );
            }
        }
    }
    if !plan.retained.is_empty() {
        answer["noticeParents"] = json!(plan.retained);
        answer["names"] = json!(plan.names);
    }
    Ok(answer)
}

pub(crate) enum HandOffWorkers<'a> {
    Direct(&'a BTreeSet<AgentIdV1>),
    Queued {
        workers: &'a BTreeSet<AgentIdV1>,
        since_launch: Duration,
    },
}

/// The recipient has already taken the work. Each worker has its own
/// transaction so a refusal leaves its siblings and their receipts intact.
pub(crate) async fn hand_off_workers(
    state: &ServiceState,
    from: &AgentIdV1,
    key: &str,
    to: &AgentIdV1,
    workers: HandOffWorkers<'_>,
    answer: &mut Value,
) -> Result<(), BackendDispatchError> {
    // Share the wait across all workers. The queue can try a pending
    // steer again on its next pass without delaying other starts.
    let (workers, wait, retry_pending) = match workers {
        HandOffWorkers::Direct(ids) => (ids, MOVE_WAIT, false),
        HandOffWorkers::Queued {
            workers,
            since_launch,
        } => (
            workers,
            Duration::from_millis(200),
            since_launch < Duration::from_secs(10 * 60),
        ),
    };
    if workers.is_empty() {
        return Ok(());
    }
    let deadline = Instant::now() + wait;
    let mut pending = None;
    let mut moved = 0;
    let choice = AgentManagerChoiceV1::Agent(to.clone());
    let mut failed = Vec::new();
    let mut quiet = Vec::new();
    for worker in workers {
        let ids = std::slice::from_ref(worker);
        let attempt = retry_move(state, deadline, || async {
            // A concurrent retry may have finished while we were waiting.
            if state
                .store
                .hand_off_workers(from, key)
                .await
                .map_err(|_| unavailable())?
                .contains(worker)
            {
                return Ok(Vec::new());
            }
            if notices::receiving(&state.store, worker).await?.as_ref() == Some(to) {
                state
                    .store
                    .record_handed_worker(from, key, to, worker)
                    .await
                    .map_err(|_| unavailable())?;
                return Ok(Vec::new());
            }
            check_choice(&state.store, ids, &choice).await?;
            let plan = notices::plan(state, ids, &choice, Some(from)).await?;
            if plan.moves.is_empty() {
                return Err(request_invalid());
            }
            choose_own(state, ids, &choice, &plan.moves, Some((from, key))).await?;
            Ok(plan.quiet)
        })
        .await;
        match attempt {
            Ok(not_told) => {
                quiet.extend(not_told);
                moved += 1;
                state.agent_manager_changes.announce(worker);
            }
            Err(error) => {
                if retry_pending && error.code == "agent_manager_steer_pending" {
                    pending = Some(error);
                }
                failed.push(worker);
            }
        }
    }
    if moved > 0 {
        answer["workers"] = json!(moved);
        state.agent_runtime_changes.announce(from);
    }
    if let Some(error) = pending {
        return Err(error);
    }
    if !failed.is_empty() {
        answer["failedWorkers"] = json!(failed);
    }
    if !quiet.is_empty() {
        answer["leadsNotTold"] = json!(quiet);
    }
    Ok(())
}
