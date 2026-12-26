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

use dure_app::{
    AgentIdV1, AgentSpawnJournalStateV1, AgentSpawnJournalStore as _, DomainStore as _,
};
use dure_team::host::RecentPage;
use dure_team::id::{AgentRef, ClientId, OrgId, PrincipalKind, ResourceId};
use serde::Deserialize;
use serde_json::{Value, json};

use super::notices::Sender;
use super::personal_ops::{Versioned, decided, here, opened, parse, personal_error};
use crate::backend_log::event::WorkStep;
use crate::team::{Decided, PersonalWorkspace, Said, record_work_failed};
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
    let record = state
        .store
        .agent(&agent_id)
        .await
        .map_err(|error| BackendDispatchError::from(format!("team_storage_failed: {error}")))?;
    Ok(match record {
        Some(record) => Some(state.phone_hub.agent_name(&state.store, record).await),
        None => None,
    })
}

/// Whether a start of `agent` was recorded and not given up.
async fn start_goes_on(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Result<bool, BackendDispatchError> {
    let run = state.store.agent_spawn_receipt_by_agent_id(agent).await;
    Ok(run
        .map_err(|error| BackendDispatchError::from(format!("team_storage_failed: {error}")))?
        .is_some_and(|run| run.state != AgentSpawnJournalStateV1::Failed))
}

/// Fills in what the core does not know of this backend's agents in a
/// `recent` page: the name each goes by, the one it last went by once it is
/// gone, whether this backend still runs it, and its provider and project,
/// which one read says for the whole page (#3622).
pub(super) async fn name_parties(
    state: &ServiceState,
    opened: &crate::team::Opened,
    page: &mut RecentPage,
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
    for agent in agents() {
        if let std::collections::btree_map::Entry::Vacant(slot) = live.entry(agent) {
            let name = live_name(state, slot.key()).await?;
            slot.insert(name);
        }
    }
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
    // An agent without a record never ran here. Its start may still be on
    // its way, or wait for another try, with the person's first message.
    let mut starting = std::collections::BTreeSet::new();
    for id in ids {
        if !origins.contains_key(id.as_str()) && start_goes_on(state, &id).await? {
            starting.insert(id.as_str().to_owned());
        }
    }
    for row in &mut page.items {
        let mut parties = row.with.iter_mut();
        if let Some(party) = parties.next()
            && let Some(agent) = &party.agent_id
        {
            let now = live.get(agent).cloned().flatten();
            party.here = Some(now.is_some() || starting.contains(agent.as_str()));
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
    Kept(KeptAt),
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
    let secret = said.held;
    let posted = opened
        .say(&home, agent, sender.name.clone(), said, client_id)
        .await;
    match posted {
        Ok(Decided::Done((conversation, seq, answers_the_person))) => Keeping::Kept(KeptAt {
            organization: opened.organization.clone(),
            conversation,
            seq,
            answers_the_person,
            secret,
        }),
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
