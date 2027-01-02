//! The person's direct conversation with one of this backend's agents
//! (#2651): what the agent says with `dure notify` is kept there until it is
//! read, and the person answers there.
//!
//! - `team.personal_open`: the person writes to an agent first. One request:
//!   this backend finds the agent in its own records, makes it known with no
//!   managers, and opens their conversation.
//! - The list of those conversations is the core's `recent` read, through
//!   `team.personal_query`; this backend adds what only it knows of its
//!   agents ([`name_parties`]).
//! - [`keep_notice`]: an agent's notice, kept as its message to the person.

use std::sync::Arc;
use std::time::Duration;

use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use dure_app::{AgentIdV1, AgentSpawnJournalStateV1, AgentSpawnStageV1, DomainStore as _};
use dure_hub_protocol::personal::{FailedStart, StartStage};
use dure_team::host::RecentPage;
use dure_team::id::{AgentRef, ClientId, OrgId, PrincipalKind, ResourceId};
use serde::Deserialize;
use serde_json::{Value, json};

use super::notices::Sender;
use super::personal_ops::{Versioned, decided, here, opened, parse, personal_error};
use crate::backend_log::event::WorkStep;
use crate::team::{Decided, PersonalWorkspace, Said, Versions, record_work_failed};
use crate::{BackendDispatchError, ServiceState};

pub(crate) const OPEN: &str = "team.personal_open";

/// How long a notice waits for this backend to host the workspace, as it
/// does again a moment after an update.
const HOSTING_WAIT: Duration = Duration::from_secs(2);

/// Serves `operation` on `given`, for a phone's request, or on the
/// workspace this backend hosts now.
pub(super) async fn dispatch(
    state: &ServiceState,
    given: Option<&Arc<PersonalWorkspace>>,
    operation: &str,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    match operation {
        OPEN => open(state, given, parse(body)?).await,
        _ => Err(BackendDispatchError::terminal("team_operation_unknown")),
    }
}

/// The person opens their direct conversation with one of this backend's
/// agents, by its id here. Asked again, it answers the same conversation.
async fn open(
    state: &ServiceState,
    given: Option<&Arc<PersonalWorkspace>>,
    request: OpenRequest,
) -> Result<Value, BackendDispatchError> {
    let unknown = || {
        BackendDispatchError::terminal("team_agent_unknown")
            .with_message("this backend runs no such agent")
    };
    let agent = AgentRef::new(request.agent_id.as_str()).map_err(|_| unknown())?;
    let Some(name) = live_name(state, &agent).await? else {
        return Err(unknown());
    };
    let (opened, home) = opened(state, given).await?;
    let opening = opened.open_with(&home, agent, name).await;
    Ok(decided(
        opening.map_err(personal_error)?,
        |(conversation, principal)| json!({ "schemaVersion": 1, "conversation": conversation, "principal": principal }),
    ))
}

/// The name the person knows `agent` by now
/// ([`PhoneHubService::agent_name`](crate::phone_hub::PhoneHubService::agent_name)),
/// or none once this backend no longer runs it.
async fn live_name(
    state: &ServiceState,
    agent: &AgentRef,
) -> Result<Option<String>, BackendDispatchError> {
    if !here(state, agent).await? {
        return Ok(None);
    }
    let Ok(agent_id) = AgentIdV1::new(agent.as_str()) else {
        return Ok(None);
    };
    current_name(state, &agent_id).await
}

async fn current_name(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Option<String>, BackendDispatchError> {
    let record = state
        .store
        .agent(agent_id)
        .await
        .map_err(|error| BackendDispatchError::from(format!("team_storage_failed: {error}")))?;
    Ok(match record {
        Some(record) => Some(state.phone_hub.agent_name(&state.store, record).await),
        None => None,
    })
}

/// A null annotation means the record could not be read. The phone keeps
/// that conversation's last known start until the next authoritative read.
pub(super) type Starts = std::collections::BTreeMap<String, Option<FailedStart>>;

const CUT_OFF_MS: i64 = 10 * 60_000;

/// Same boundary as readingOf in failedStart.ts and CUT_OFF_MS in startOutcome.ts.
/// Used again under the operation lock when a phone asks to discard a start.
pub(super) fn failed_start(
    state: AgentSpawnJournalStateV1,
    stage: Option<AgentSpawnStageV1>,
    code: Option<&str>,
    launched: bool,
    at: i64,
    now: i64,
) -> Option<FailedStart> {
    use AgentSpawnJournalStateV1 as State;
    use AgentSpawnStageV1 as Stage;
    if launched || !(1..=8_640_000_000_000_000).contains(&at) {
        return None;
    }
    let stage = match state {
        State::Failed if code == Some(crate::folder_questions::DECLINED) => {
            return Some(FailedStart {
                start_failed_at_ms: at as u64,
                stage: StartStage::FolderNotTrusted,
                reason: None,
            });
        }
        State::RetryRequired if code != Some(crate::folder_questions::WAITING) => match stage? {
            Stage::Worktree => StartStage::Worktree,
            Stage::RuntimeLaunch => StartStage::RuntimeLaunch,
            Stage::StructuredLaunch => StartStage::StructuredLaunch,
            _ => return None,
        },
        State::Applying | State::InspectBeforeRetry if now.saturating_sub(at) >= CUT_OFF_MS => {
            StartStage::Interrupted
        }
        _ => return None,
    };
    Some(FailedStart {
        start_failed_at_ms: at as u64,
        stage,
        reason: code.and_then(|code| serde_json::from_value(json!(code)).ok()),
    })
}

/// Read the same projection once for both discards and failure details.
/// A removed runtime leaves its history. Only a discarded start loses its row.
async fn phone_name(
    state: &ServiceState,
    agent: &AgentRef,
    starts: &mut Starts,
    discarded: &mut std::collections::BTreeSet<AgentRef>,
    now: i64,
) -> Result<Option<String>, BackendDispatchError> {
    let Ok(id) = AgentIdV1::new(agent.as_str()) else {
        return Ok(None);
    };
    let observed = read_from(&state.store, &id)
        .await
        .map_err(BackendDispatchError::from)?;
    if observed.is_removed() {
        return Ok(None);
    }
    if matches!(observed, AgentRuntimeObservedV1::Unmanaged) {
        match state.store.recent_agent_start(&id).await {
            Ok(Some(run)) if run.backend_id == state.descriptor.backend_id => {
                let ended = run.state == AgentSpawnJournalStateV1::Failed;
                if !run.launched
                    && matches!(
                        run.state,
                        AgentSpawnJournalStateV1::Applying
                            | AgentSpawnJournalStateV1::InspectBeforeRetry
                    )
                    && (1..=now).contains(&run.updated_at_ms)
                    && now - run.updated_at_ms < CUT_OFF_MS
                {
                    state
                        .phone_hub
                        .personal_progress
                        .invalidate_at(run.updated_at_ms + CUT_OFF_MS);
                }
                if let Some(start) = failed_start(
                    run.state,
                    run.stage,
                    run.code.as_deref(),
                    run.launched,
                    run.updated_at_ms,
                    now,
                ) {
                    starts.insert(agent.as_str().to_owned(), Some(start));
                }
                if ended {
                    if run.code.as_deref() == Some(crate::agent_spawn_discard::DISCARDED) {
                        discarded.insert(agent.clone());
                    }
                    return Ok(None);
                }
            }
            Err(_) => {
                starts.insert(agent.as_str().to_owned(), None);
            }
            _ => {}
        }
    }
    current_name(state, &id).await
}

/// Fills in what the core does not know of this backend's agents in a
/// resolved quote: the current or last-known names of the agent whose DM the
/// quote came from and of the agent that asked a settled question (#5695).
pub(super) async fn name_quote(
    state: &ServiceState,
    opened: &crate::team::Opened,
    quote: &mut dure_team::quote::ResolvedQuote,
) -> Result<(), BackendDispatchError> {
    let mut agents = Vec::new();
    if let Some(agent) = &quote.place.with_agent {
        agents.push(agent.clone());
    }
    if let Some(agent) = quote
        .question
        .as_ref()
        .and_then(|question| question.asked_by_agent.as_ref())
    {
        agents.push(agent.clone());
    }
    if agents.is_empty() {
        return Ok(());
    }
    let last = opened
        .last_names(agents.clone())
        .await
        .map_err(personal_error)?;
    let mut names = std::collections::BTreeMap::new();
    for agent in agents {
        if let std::collections::btree_map::Entry::Vacant(slot) = names.entry(agent) {
            let live = live_name(state, slot.key()).await?;
            let fallback = last.get(slot.key()).cloned();
            slot.insert(live.or(fallback));
        }
    }
    if let Some(agent) = &quote.place.with_agent {
        quote.place.with_agent_name = names.get(agent).cloned().flatten();
    }
    if let Some(question) = &mut quote.question
        && let Some(agent) = &question.asked_by_agent
    {
        question.asked_by_agent_name = names.get(agent).cloned().flatten();
    }
    Ok(())
}

/// Fills in what the core does not know of this backend's agents in a
/// `recent` page: the name each goes by, the one it last went by once it is
/// gone, whether this backend still runs it, and its provider and project,
/// which one read says for the whole page (#3622).
pub(super) async fn name_parties(
    state: &ServiceState,
    opened: &crate::team::Opened,
    page: &mut RecentPage,
    mut starts: Option<&mut Starts>,
) -> Result<(), BackendDispatchError> {
    let agents = || {
        page.items
            .iter()
            .filter_map(|item| item.with.first())
            .filter(|party| party.kind.is(PrincipalKind::AGENT))
            .filter_map(|party| party.agent_id.clone())
    };
    let last = opened
        .last_names(agents().collect())
        .await
        .map_err(personal_error)?;
    let mut live = std::collections::BTreeMap::new();
    let mut discarded = std::collections::BTreeSet::new();
    let now = crate::now_ms().unwrap_or_default();
    for agent in agents() {
        if let std::collections::btree_map::Entry::Vacant(slot) = live.entry(agent) {
            let agent = slot.key();
            let name = match starts.as_deref_mut() {
                Some(starts) => phone_name(state, agent, starts, &mut discarded, now).await?,
                None => live_name(state, agent).await?,
            };
            slot.insert(name);
        }
    }
    page.items.retain(|item| {
        !item
            .with
            .first()
            .and_then(|party| party.agent_id.as_ref())
            .is_some_and(|agent| discarded.contains(agent))
    });
    let ids: Vec<_> = live
        .keys()
        .filter_map(|agent| AgentIdV1::new(agent.as_str()).ok())
        .collect();
    let origins: std::collections::BTreeMap<_, _> = state
        .store
        .agent_origins(&ids)
        .await
        .map_err(|error| BackendDispatchError::from(format!("team_storage_failed: {error}")))?
        .into_iter()
        .map(|origin| (origin.agent_id.as_str().to_owned(), origin))
        .collect();
    for row in &mut page.items {
        let mut parties = row.with.iter_mut();
        if let Some(party) = parties.next()
            && let Some(agent) = &party.agent_id
        {
            let now = live.get(agent).cloned().flatten();
            party.here = Some(now.is_some());
            party.name = now.or_else(|| last.get(agent).cloned());
            if let Some(origin) = origins.get(agent.as_str()) {
                party.provider = Some(origin.provider_id.as_str().to_owned());
                party.project.clone_from(&origin.project_name);
            }
        }
        // Only the first party is a DM target. A phone may also need a
        // speaker for an old order. Use the current title once per lead
        // on this page, without publishing a second address or a raw ID.
        for speaker in parties {
            let Some(agent) = speaker.agent_id.take() else {
                continue;
            };
            let name = match live.entry(agent.clone()) {
                std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
                std::collections::btree_map::Entry::Vacant(slot) => {
                    slot.insert(live_name(state, &agent).await.ok().flatten())
                }
            };
            speaker.name = name.clone().filter(|name| name != agent.as_str());
        }
    }
    Ok(())
}

/// Where a kept notice stands.
#[derive(Clone, Debug)]
pub(crate) struct KeptAt {
    pub(crate) organization: OrgId,
    pub(crate) conversation: ResourceId,
    pub(crate) seq: u64,
    /// It answers what the person wrote to the agent
    /// ([`Opened::say`](crate::team::Opened::say)).
    pub(crate) answers_the_person: bool,
    /// A secret card opens here, but its phone alert takes no answer.
    pub(crate) secret: bool,
}

impl KeptAt {
    /// The notice's id: its place, which a phone opens it by.
    pub(crate) fn notice(&self) -> String {
        format!("{}:{}", self.conversation, self.seq)
    }

    pub(crate) fn json(&self) -> Value {
        json!({
            "organizationId": self.organization,
            "conversation": self.conversation,
            "seq": self.seq,
        })
    }
}

/// What became of keeping a notice.
#[derive(Clone, Debug)]
pub(crate) enum Keeping {
    Kept(KeptAt, Versions),
    /// Why not, by the contract's name, and the core's refusal when it
    /// refused.
    NotKept(&'static str, Option<Value>),
}

/// Keeps what `sender`, one of this backend's agents, says to the person:
/// its message in their direct conversation, opened first if it must be.
/// While this backend does not host the workspace, as for a moment at an
/// update, it waits a little for it.
pub(crate) async fn keep_notice(state: &ServiceState, sender: &Sender, said: Said) -> Keeping {
    let unavailable = Keeping::NotKept("store_unavailable", None);
    let Ok(agent) = AgentRef::new(sender.agent_id.as_str()) else {
        return Keeping::NotKept("not_an_agent", None);
    };
    let deadline = tokio::time::Instant::now() + HOSTING_WAIT;
    let (opened, home) = loop {
        match opened(state, None).await {
            Ok(opened) => break opened,
            Err(_) if tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(error) => {
                record_work_failed(WorkStep::KeepNotice, Some(&sender.agent_id), &error);
                return unavailable;
            }
        }
    };
    let Some(client_id) = notice_client_id() else {
        return unavailable;
    };
    // A later turn can speak before the route's next pass. Give any
    // finished answer its place first. The current turn has no end yet.
    // If history is unavailable the route can still recover behind this
    // notice using the next turn's start. Wake the route for retries
    // and its once-per-turn diagnostics even if it has already slept.
    let replies = super::personal_replies::finish_with_read_limit(
        state,
        &opened,
        &home,
        &sender.agent_id,
        true,
        Some(Duration::from_millis(250)),
    )
    .await;
    if !matches!(replies, Ok(result) if !result.waiting || result.posted)
        && let Ok(wake) = state.phone_hub.personal_route_wake().await
    {
        wake.notify_one();
    }
    let secret = said.held;
    let posted = opened
        .say(&home, agent, sender.name.clone(), said, client_id)
        .await;
    match posted {
        Ok(Decided::Done(placed)) => Keeping::Kept(
            KeptAt {
                organization: opened.organization.clone(),
                conversation: placed.conversation,
                seq: placed.seq,
                answers_the_person: placed.answers_the_person,
                secret,
            },
            placed.versions,
        ),
        Ok(Decided::Refused(refusal)) => Keeping::NotKept("refused", Some(json!(refusal))),
        Ok(Decided::RefusedAtHome(refusal)) => Keeping::NotKept("refused", Some(json!(refusal))),
        Err(error) => {
            record_work_failed(WorkStep::KeepNotice, Some(&sender.agent_id), &error);
            unavailable
        }
    }
}

/// A new client id for one notice: each is kept once.
fn notice_client_id() -> Option<ClientId> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    ClientId::new(format!("n-{hex}")).ok()
}

/// The person names an agent by its id on this backend.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OpenRequest {
    schema_version: u16,
    agent_id: String,
}

impl Versioned for OpenRequest {
    fn schema_version(&self) -> u16 {
        self.schema_version
    }
}
