//! What this computer does with one entry a link read (#1799, slice 3c):
//! it decides it, delivered or not, or holds it to try again.
//!
//! The remote names the recipient; this computer alone decides who that
//! is, among its own agents that run or can resume, and only among those
//! the consent opens up. A recipient that isn't here is told at once. A
//! message goes into the recipient's inbox, never to its terminal: a Chat
//! agent gets it as input that starts a turn of its own once nothing waits
//! for an answer, so it can't answer a question or an approval.
//!
//! A child Run's result (slice 4) goes only to the agent that started the
//! Run, as this computer recorded it: never to a name, and never to another
//! agent, also one that took the parent's name. It is delivered as a
//! message is.
//!
//! The profile's budget was spent when the entry was read. Each entry given
//! spends its recipient's budget for its kind; while that is spent, or the
//! recipient has enough of that kind waiting from this profile, or can't
//! receive now, the entry is held.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use dure_app::{
    AgentIdV1, CLIENT_LINK_MAX_AGENTS_NAMED_V1, CLIENT_OUTBOX_ENTRY_TTL_MS_V1, ClientLinkConsentV1,
    ClientLinkDeliveryOutcomeV1, ClientLinkDeliveryV1, ClientLinkRunV1, ClientLinkScopeV1,
    ClientOutboxContentV1, ClientOutboxEntryV1, ClientOutboxOutcomeV1, ClientOutboxRecipientV1,
    DomainStore, agent_name_key,
};
use tokio::time::Instant;

use super::budget::Budgets;
use super::link::Gate;
use super::message::{EntryKey, Kind, frame, frame_child_result, remote_sender, waiting_patterns};
use super::reach::{account_of, profile_ids};
use crate::ServiceState;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, Resting, remote_notice};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_unwaited};
use crate::capability_wire::clock;
use crate::child_result_delivery::ChildParent;
use agent_orchestration::domain::InteractionSender;

/// How long an entry held for a reason no budget names waits before it is
/// tried again: its recipient can't receive now, or has enough waiting.
pub(crate) const RECHECK: Duration = Duration::from_secs(30);

/// How long a store or clock failure holds an entry.
pub(super) const RETRY: Duration = Duration::from_secs(5);

/// Unread inbox Messages of one kind from one profile at which an agent's
/// next of that kind waits.
const MAX_UNREAD_PER_RECIPIENT: u32 = 32;

/// How far back an unread Message counts: one left in a Session that ended
/// stops holding the next back after this.
const UNREAD_COUNTS_FOR_MS: i64 = 24 * 60 * 60 * 1000;

/// Queued inputs of one kind from one profile at which a Chat agent's next
/// of that kind waits.
const MAX_QUEUED_PER_RECIPIENT: u32 = 2;

/// What opening a recipient's countable inbox for a remote delivery yields.
pub(super) enum OpenInbox {
    Ready(Box<AgentInbox>),
    /// No such agent here, or one that can never receive again.
    NotHere,
    /// Stopped, changing runtime, lacking a countable inbox, or Session gone
    /// for now.
    Later,
}

/// Resolves `recipient`'s countable inbox for a remote delivery. A terminal
/// without an inbox waits for one: the bounds below count what waits in an
/// inbox, and typed text leaves nothing to count.
pub(super) async fn open_inbox(state: &ServiceState, recipient: &AgentIdV1) -> OpenInbox {
    let parent = ChildParent::Agent {
        agent_id: recipient.clone(),
        session: None,
    };
    match AgentInbox::waking(state, &parent).await {
        Ok(Some(
            AgentInbox::Terminal(_)
            | AgentInbox::Resting(Resting {
                has_inbox: false, ..
            }),
        )) => OpenInbox::Later,
        Ok(Some(inbox)) => OpenInbox::Ready(Box::new(inbox)),
        Ok(None) => OpenInbox::NotHere,
        Err(_) => OpenInbox::Later,
    }
}

/// Whether `inbox` still has room under the waiting bound for `source` and
/// `kind`: a Chat conversation bounds only its queued inputs, and a terminal
/// inbox bounds only its unread Messages.
pub(super) async fn inbox_has_room(
    state: &ServiceState,
    inbox: &AgentInbox,
    source: &str,
    recipient: &AgentIdV1,
    kind: Kind,
    now_ms: i64,
) -> Result<bool, dure_app::DomainStoreErrorV1> {
    let (interactions, (input_prefix, input_suffix)) = waiting_patterns(source, recipient, kind);
    match inbox {
        AgentInbox::Conversation(_) => Ok(state
            .store
            .client_link_queued((&input_prefix, &input_suffix))
            .await?
            < MAX_QUEUED_PER_RECIPIENT),
        AgentInbox::Session(_)
        | AgentInbox::Resting(Resting {
            has_inbox: true, ..
        }) => Ok(state
            .store
            .client_link_unread(&interactions, now_ms.saturating_sub(UNREAD_COUNTS_FOR_MS))
            .await?
            < MAX_UNREAD_PER_RECIPIENT),
        AgentInbox::Terminal(_)
        | AgentInbox::Resting(Resting {
            has_inbox: false, ..
        }) => Ok(false),
    }
}

/// An entry as a link holds it until it is decided.
#[derive(Clone, Debug)]
pub(crate) struct Held {
    pub(crate) epoch: String,
    pub(crate) entry_id: String,
    /// The entry, when this computer reads it.
    pub(crate) entry: Option<Box<ClientOutboxEntryV1>>,
    /// When this computer read it.
    pub(crate) read_at_ms: i64,
    /// The agent here it is for, once found: it isn't looked for again.
    pub(crate) recipient: Option<AgentIdV1>,
}

impl Held {
    /// An entry this computer reads.
    pub(crate) fn readable(epoch: &str, entry: ClientOutboxEntryV1, read_at_ms: i64) -> Self {
        Self {
            epoch: epoch.to_owned(),
            entry_id: entry.entry_id.clone(),
            entry: Some(Box::new(entry)),
            read_at_ms,
            recipient: None,
        }
    }

    /// An entry with an ID this computer reads, and nothing else it does.
    pub(crate) fn unreadable(epoch: &str, entry_id: &str, read_at_ms: i64) -> Self {
        Self {
            epoch: epoch.to_owned(),
            entry_id: entry_id.to_owned(),
            entry: None,
            read_at_ms,
            recipient: None,
        }
    }

    /// What it delivers. An entry this computer doesn't read is never
    /// given, and counts as a message.
    pub(crate) fn kind(&self) -> Kind {
        self.entry
            .as_ref()
            .map_or(Kind::Message, |entry| Kind::of(entry))
    }

    /// Its key, read over `profile_id`.
    pub(crate) fn key(&self, profile_id: &str) -> EntryKey {
        EntryKey::of(profile_id, &self.epoch, &self.entry_id)
    }

    /// The profile of the backend a relay is for.
    pub(crate) fn relayed_to(&self) -> Option<&str> {
        match &self.entry.as_deref()?.recipient {
            ClientOutboxRecipientV1::Relay(relay) => Some(&relay.profile_id),
            _ => None,
        }
    }

    /// What a message names its recipient here by, until that is found.
    pub(crate) fn named_message(&self) -> Option<String> {
        let entry = self.entry.as_deref()?;
        (self.recipient.is_none()
            && self.relayed_to().is_none()
            && matches!(entry.content, ClientOutboxContentV1::Message { .. }))
        .then(|| entry.recipient.key())
    }

    /// The lane it waits in, once its recipient is found.
    pub(crate) fn lane(&self) -> Option<Lane> {
        self.recipient.as_ref().map(|agent| Lane {
            kind: self.kind(),
            agent: agent.clone(),
            on: self.relayed_to().map(str::to_owned),
        })
    }

    /// Whether it is let go unsettled: the remote no longer hands it out,
    /// or it was held as long as a remote keeps an entry, whatever the
    /// remote says it keeps it for.
    pub(crate) fn expired(&self, now_ms: i64) -> bool {
        now_ms.saturating_sub(self.read_at_ms) >= CLIENT_OUTBOX_ENTRY_TTL_MS_V1
            || self
                .entry
                .as_ref()
                .is_some_and(|entry| entry.expires_at_ms <= now_ms)
    }
}

/// Who an entry waits for: one agent here, for one kind of entry. Each lane
/// keeps its order, and an entry held holds back only its own lane: a
/// parent's messages never wait behind its children's results, nor these
/// behind its messages.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Lane {
    pub(crate) kind: Kind,
    pub(crate) agent: AgentIdV1,
    /// The profile of the backend the agent is on, for a relay; `None`
    /// here.
    pub(crate) on: Option<String>,
}

/// What became of one held entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Decision {
    /// Decided: report it to the remote.
    Settle(ClientOutboxOutcomeV1),
    /// Held until `until`. `recipient` names the lane it waits in, whose
    /// later entries wait behind it.
    Wait {
        recipient: Option<Lane>,
        until: Instant,
    },
    /// Held as `Wait` is, because the backend its lane is on couldn't take
    /// it: a link holds a relay only so long for that.
    Untaken {
        recipient: Option<Lane>,
        until: Instant,
    },
    /// The consent it was read under changed: nothing more is delivered
    /// under it.
    Stop,
}

/// Who an entry's recipient is here.
enum Recipient {
    Agent(AgentIdV1),
    /// A stopped agent whose close admits a successor (`dure stop --keep`).
    /// An entry for it waits in its lane when no live namesake exists, and is
    /// looked up again so a live namesake started meanwhile takes it.
    Stopped(AgentIdV1),
    /// An agent that may be launching. An entry for it waits in its lane, and
    /// is looked up again: by then its name may go to another agent.
    Launching(AgentIdV1),
    /// An agent whose removal isn't finished, and can still be refused. An
    /// entry for it waits in the same way.
    Leaving(AgentIdV1),
    /// No agent here the consent opens up by that name or ID, that runs or
    /// can resume; or a name several share. For a child's result: no Run
    /// recorded here that it fits, or a parent that can't receive again.
    NotHere,
}

/// Decides `held`, read under `consent` at its gate's `generation`. An
/// entry for a lane in `waiting`, where an earlier entry already waits,
/// waits behind it until that one may go.
pub(crate) async fn decide(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    (gate, generation): (&Gate, u64),
    held: &mut Held,
    budgets: &Mutex<Budgets>,
    waiting: &HashMap<Lane, Instant>,
    now: Instant,
) -> Decision {
    let retry = |recipient: Option<Lane>, after: Duration| Decision::Wait {
        recipient,
        until: now + after,
    };
    if let Some(lane) = held.lane()
        && let Some(until) = waiting.get(&lane)
    {
        return Decision::Wait {
            recipient: Some(lane),
            until: *until,
        };
    }
    let key = held.key(&consent.profile_id);
    // Two profiles of one backend can each have a link for a moment, while
    // one of them isn't pinned again yet after an update.
    let Some(_alone) = state.client_links.decide_alone(key.digest()) else {
        return retry(None, RETRY);
    };
    if let Some(before) = decided_before(state, consent, held, &key).await {
        return before;
    }
    let Some(entry) = &held.entry else {
        return keep(
            state,
            consent,
            &key,
            ClientLinkDeliveryOutcomeV1::NotDelivered,
        )
        .await;
    };
    if let ClientOutboxRecipientV1::Relay(relay) = &entry.recipient {
        let (entry, relay) = ((**entry).clone(), relay.clone());
        return super::relay::decide(
            state,
            consent,
            (gate, generation),
            held,
            &key,
            &entry,
            &relay,
            waiting,
            now,
        )
        .await;
    }
    let kind = Kind::of(entry);
    let recipient = match &held.recipient {
        Some(recipient) => recipient.clone(),
        None => match find(state, consent, entry).await {
            Ok(Recipient::Agent(agent_id)) => {
                held.recipient = Some(agent_id.clone());
                agent_id
            }
            Ok(
                Recipient::Stopped(agent_id)
                | Recipient::Launching(agent_id)
                | Recipient::Leaving(agent_id),
            ) => agent_id,
            Ok(Recipient::NotHere) => {
                return keep(
                    state,
                    consent,
                    &key,
                    ClientLinkDeliveryOutcomeV1::NotDelivered,
                )
                .await;
            }
            Err(()) => return retry(None, RETRY),
        },
    };
    let lane = Lane {
        kind,
        agent: recipient.clone(),
        on: None,
    };
    if let Some(until) = waiting.get(&lane) {
        return Decision::Wait {
            recipient: Some(lane),
            until: *until,
        };
    }
    let inbox = match open_inbox(state, &recipient).await {
        OpenInbox::Ready(inbox) => inbox,
        OpenInbox::NotHere => {
            return keep(
                state,
                consent,
                &key,
                ClientLinkDeliveryOutcomeV1::NotDelivered,
            )
            .await;
        }
        OpenInbox::Later => return retry(Some(lane), RECHECK),
    };
    let ready = lock(budgets).recipient_ready_at(kind, &recipient, now);
    if ready > now {
        return Decision::Wait {
            recipient: Some(lane),
            until: ready,
        };
    }
    let Ok(now_ms) = clock() else {
        return retry(Some(lane), RETRY);
    };
    match inbox_has_room(state, &inbox, &consent.profile_id, &recipient, kind, now_ms).await {
        Ok(true) => {}
        Ok(false) => return retry(Some(lane), RECHECK),
        Err(_) => return retry(Some(lane), RETRY),
    }
    let (title, markdown) = match &entry.content {
        ClientOutboxContentV1::Message { text } => {
            frame(&consent.profile_id, &entry.sender.agent_id, text)
        }
        ClientOutboxContentV1::ChildResult {
            operation_id,
            outcome,
            response,
        } => frame_child_result(
            &consent.profile_id,
            &entry.sender.agent_id,
            operation_id,
            *outcome,
            response.as_deref(),
        ),
    };
    // The barrier: a consent that changed since the link began, even while
    // this entry was being decided, delivers nothing more, and a change
    // waits for this delivery to end.
    let open = gate.read().await;
    if *open != generation {
        return Decision::Stop;
    }
    let from = InteractionSender::remote(remote_sender(&consent.profile_id, &entry.sender));
    let given = inbox
        .deliver(
            state,
            InboxMessage {
                ids: key.ids_for(&recipient, kind),
                title,
                markdown,
                chat_notice: matches!(entry.content, ClientOutboxContentV1::Message { .. })
                    .then(|| remote_notice(&from))
                    .flatten(),
                from: Some(from),
                hearing: Hearing::OwnTurn,
            },
        )
        .await;
    if given.is_err() {
        return retry(Some(lane), RECHECK);
    }
    lock(budgets).spend_recipient(kind, &recipient, now);
    let decided = keep(state, consent, &key, ClientLinkDeliveryOutcomeV1::Delivered).await;
    drop(open);
    decided
}

/// What became of `held` where it was decided already, as after a restart, a
/// report that didn't arrive, or a link that moved to another profile of the
/// backend; or that it waits, where that can't be read now. What was kept
/// stands. One that was given and whose outcome wasn't kept isn't given
/// again, whichever inbox it went to: its messages carry the profile they
/// came over, so each is looked for.
async fn decided_before(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    held: &Held,
    key: &EntryKey,
) -> Option<Decision> {
    let wait = Decision::Wait {
        recipient: None,
        until: Instant::now() + RETRY,
    };
    let Ok(profiles) = profile_ids(&state.home) else {
        return Some(wait);
    };
    let older = |profile: &String| EntryKey::of_one_profile(profile, &held.epoch, &held.entry_id);
    for key in std::iter::once(key.clone()).chain(profiles.iter().map(older)) {
        match state.store.client_link_delivery(key.digest()).await {
            Ok(Some(kept)) => return Some(Decision::Settle(outcome(kept.outcome))),
            Ok(None) => {}
            Err(_) => return Some(wait),
        }
    }
    for given in profiles.iter().flat_map(|id| [held.key(id), older(id)]) {
        match state
            .store
            .client_link_message_exists(&given.interaction_prefix(), &given.input_prefix())
            .await
        {
            Ok(true) => {
                let delivered = ClientLinkDeliveryOutcomeV1::Delivered;
                return Some(keep(state, consent, key, delivered).await);
            }
            Ok(false) => {}
            Err(_) => return Some(wait),
        }
    }
    None
}

/// Reports `held` as not delivered: the backend its lane is on couldn't take
/// it for too long, or a newer result of the same Run is held.
pub(crate) async fn refuse(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    held: &Held,
) -> Decision {
    let key = held.key(&consent.profile_id);
    // Another link may be giving it right now.
    let Some(_alone) = state.client_links.decide_alone(key.digest()) else {
        return Decision::Wait {
            recipient: None,
            until: Instant::now() + RETRY,
        };
    };
    if let Some(before) = decided_before(state, consent, held, &key).await {
        return before;
    }
    keep(
        state,
        consent,
        &key,
        ClientLinkDeliveryOutcomeV1::NotDelivered,
    )
    .await
}

pub(super) fn lock(budgets: &Mutex<Budgets>) -> std::sync::MutexGuard<'_, Budgets> {
    budgets.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps what became of the entry and settles it as kept: the first outcome
/// kept stands. If it can't be kept, the entry is held, and is decided
/// again from what the store holds.
pub(super) async fn keep(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    key: &EntryKey,
    outcome_now: ClientLinkDeliveryOutcomeV1,
) -> Decision {
    let held = Decision::Wait {
        recipient: None,
        until: Instant::now() + RETRY,
    };
    let Ok(decided_at_ms) = clock() else {
        return held;
    };
    match state
        .store
        .record_client_link_delivery(&ClientLinkDeliveryV1 {
            digest: key.digest().to_owned(),
            profile_id: consent.profile_id.clone(),
            outcome: outcome_now,
            decided_at_ms,
        })
        .await
    {
        Ok(kept) => Decision::Settle(outcome(kept.outcome)),
        Err(_) => held,
    }
}

fn outcome(outcome: ClientLinkDeliveryOutcomeV1) -> ClientOutboxOutcomeV1 {
    match outcome {
        ClientLinkDeliveryOutcomeV1::Delivered => ClientOutboxOutcomeV1::Delivered,
        ClientLinkDeliveryOutcomeV1::NotDelivered => ClientOutboxOutcomeV1::NotDelivered,
    }
}

/// The agent `entry` is for here: for a message, the one its recipient
/// names ([`resolve`]); for a child's result, the parent of the Run it
/// fits ([`recorded_parent`]).
async fn find(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    entry: &ClientOutboxEntryV1,
) -> Result<Recipient, ()> {
    match &entry.content {
        ClientOutboxContentV1::Message { .. } => resolve(state, consent, &entry.recipient).await,
        ClientOutboxContentV1::ChildResult { operation_id, .. } => {
            recorded_parent(state, consent, entry, operation_id).await
        }
    }
}

/// The agent here that started the Run a child's result is for, as this
/// computer recorded it for this profile, or for another of the account its
/// server proved it is: only when the result comes from that Run's child and
/// names that agent by Agent ID, and while that agent runs or can resume. The parent is never
/// looked for by name, so a parent that ended or was replaced, by an agent
/// of the same name or not, hears nothing.
async fn recorded_parent(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    entry: &ClientOutboxEntryV1,
    operation_id: &dure_app::OperationIdV1,
) -> Result<Recipient, ()> {
    for profile in account_of(&state.home, consent)? {
        let recorded = state
            .store
            .client_link_run(
                &profile.profile_id,
                &profile.destination.backend_id,
                operation_id,
            )
            .await
            .map_err(|_| ())?;
        let fits = |run: &ClientLinkRunV1| {
            entry.sender.agent_id == run.child_agent_id
                && entry.recipient == ClientOutboxRecipientV1::AgentId(run.parent_agent_id.clone())
        };
        if let Some(run) = recorded.filter(fits) {
            return reachable(state, run.parent_agent_id).await;
        }
    }
    Ok(Recipient::NotHere)
}

/// The agent the remote names, as this computer finds it: an exact Agent ID
/// first, then the one live agent with that display or given name (preferring
/// active agents over launching, then stopped-with-keep, then leaving),
/// and only those the consent opens up. When no direct name matches and the
/// selector has `project/name`, matching agents are filtered to that project's
/// display name. When still none matches, the beginning of an Agent ID, as
/// `dure` text shows one (#2924), reaches the one agent the consent opens up
/// that it fits, whether it runs, is stopped, may be launching or is being
/// removed; one that fits several reaches nobody, as one that fits none does.
/// `Err` when the store can't be read now.
async fn resolve(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    recipient: &ClientOutboxRecipientV1,
) -> Result<Recipient, ()> {
    let named = match recipient {
        ClientOutboxRecipientV1::AgentId(agent_id) => {
            return reachable_in_scope(state, consent, agent_id.clone()).await;
        }
        ClientOutboxRecipientV1::Name(name) => name,
        // This computer relays nothing yet: it doesn't name the relay
        // feature, so a remote hands it none, and one handed anyway reaches
        // no agent here.
        ClientOutboxRecipientV1::Relay(_) => return Ok(Recipient::NotHere),
    };
    if let Ok(agent_id) = AgentIdV1::new(named.clone()) {
        match reachable_in_scope(state, consent, agent_id).await? {
            Recipient::NotHere => {}
            found => return Ok(found),
        }
    }
    let project_split = named.rsplit_once('/').and_then(|(project, local)| {
        let (project_key, local_key) = (agent_name_key(project), agent_name_key(local));
        (!project_key.is_empty() && !local_key.is_empty()).then_some((project_key, local))
    });
    let (named_here, by_local_name) = state
        .store
        .agents_named_with_fallback(named, project_split.as_ref().map(|(_, local)| *local))
        .await
        .map_err(|_| ())?;
    let Some(mut fits) = in_scope(state, consent, named_here).await? else {
        return Ok(Recipient::NotHere);
    };
    if fits.iter().all(Vec::is_empty)
        && let Some((project_key, _)) = project_split
        && !by_local_name.is_empty()
    {
        let mut in_project = Vec::new();
        for chunk in by_local_name.chunks(500) {
            let origins = state.store.agent_origins(chunk).await.map_err(|_| ())?;
            for origin in origins {
                if origin
                    .project_name
                    .as_deref()
                    .is_some_and(|display| agent_name_key(display) == project_key)
                {
                    in_project.push(origin.agent_id);
                    if in_project.len() >= CLIENT_LINK_MAX_AGENTS_NAMED_V1 {
                        break;
                    }
                }
            }
            if in_project.len() >= CLIENT_LINK_MAX_AGENTS_NAMED_V1 {
                break;
            }
        }
        let Some(project_fits) = in_scope(state, consent, in_project).await? else {
            return Ok(Recipient::NotHere);
        };
        fits = project_fits;
    }
    if fits.iter().all(Vec::is_empty)
        && let Some(beginning) = agent_id_beginning(named)
    {
        let begun = state
            .store
            .agents_with_id_beginning(&beginning)
            .await
            .map_err(|_| ())?;
        fits = match in_scope(state, consent, begun).await? {
            Some(fits) if fits.iter().map(Vec::len).sum::<usize>() <= 1 => fits,
            _ => return Ok(Recipient::NotHere),
        };
    }
    let [active, launching, stopped, leaving] = fits;
    Ok(
        match (
            active.as_slice(),
            launching.as_slice(),
            stopped.as_slice(),
            leaving.as_slice(),
        ) {
            ([agent_id], _, _, _) => Recipient::Agent(agent_id.clone()),
            ([], [agent_id], _, _) => Recipient::Launching(agent_id.clone()),
            ([], [], [agent_id], _) => Recipient::Stopped(agent_id.clone()),
            ([], [], [], [agent_id]) => Recipient::Leaving(agent_id.clone()),
            _ => Recipient::NotHere,
        },
    )
}

/// The agents among `agent_ids` the consent opens up: those that run or rest,
/// those that may be launching, those stopped with a resumable close, and those
/// being removed. `None` for a full page, where more may fit, which then names
/// none of them.
async fn in_scope(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    agent_ids: Vec<AgentIdV1>,
) -> Result<Option<[Vec<AgentIdV1>; 4]>, ()> {
    if agent_ids.len() >= CLIENT_LINK_MAX_AGENTS_NAMED_V1 {
        return Ok(None);
    }
    let mut fits: [Vec<AgentIdV1>; 4] = Default::default();
    for agent_id in agent_ids {
        match reachable_in_scope(state, consent, agent_id).await? {
            Recipient::Agent(agent_id) => fits[0].push(agent_id),
            Recipient::Launching(agent_id) => fits[1].push(agent_id),
            Recipient::Stopped(agent_id) => fits[2].push(agent_id),
            Recipient::Leaving(agent_id) => fits[3].push(agent_id),
            Recipient::NotHere => {}
        }
    }
    Ok(Some(fits))
}

/// The start of the Agent IDs a typed beginning stands for: 6 to 31 hex
/// characters of the random part of an `agent-` ID, with or without
/// `agent-`, as `dure` text shows one (#2924). A whole random part is a whole
/// ID, which only the exact lookup finds.
fn agent_id_beginning(text: &str) -> Option<String> {
    let part = text.strip_prefix("agent-").unwrap_or(text);
    let hex = part
        .bytes()
        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    ((6..32).contains(&part.len()) && hex).then(|| format!("agent-{part}"))
}

/// `agent_id`, while it runs or can resume and the consent opens it up: an
/// agent introduced over any profile of the account its server proved it is.
async fn reachable_in_scope(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    agent_id: AgentIdV1,
) -> Result<Recipient, ()> {
    if !match consent.scope {
        ClientLinkScopeV1::Any => true,
        ClientLinkScopeV1::Introduced => introduced(state, consent, &agent_id).await?,
    } {
        return Ok(Recipient::NotHere);
    }
    reachable(state, agent_id).await
}

async fn introduced(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    agent_id: &AgentIdV1,
) -> Result<bool, ()> {
    for profile in account_of(&state.home, consent)? {
        if state
            .store
            .client_link_introduced(
                &profile.profile_id,
                &profile.destination.backend_id,
                agent_id,
            )
            .await
            .map_err(|_| ())?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `agent_id`, while it runs, can resume, or may yet do so.
async fn reachable(state: &ServiceState, agent_id: AgentIdV1) -> Result<Recipient, ()> {
    // An agent that never was here, or was removed, is told at once.
    if state
        .store
        .agent(&agent_id)
        .await
        .map_err(|_| ())?
        .is_none()
    {
        return Ok(Recipient::NotHere);
    }
    let (observed, busy) = read_unwaited(state, &agent_id).await.map_err(|_| ())?;
    Ok(match observed {
        removed if removed.is_removed() => Recipient::NotHere,
        AgentRuntimeObservedV1::Stable { .. } | AgentRuntimeObservedV1::Transitioning { .. } => {
            Recipient::Agent(agent_id)
        }
        AgentRuntimeObservedV1::Closed { owner, .. } if owner.admits_successor() => {
            Recipient::Stopped(agent_id)
        }
        AgentRuntimeObservedV1::Closed { .. } => Recipient::Leaving(agent_id),
        AgentRuntimeObservedV1::Unmanaged if busy => Recipient::Launching(agent_id),
        AgentRuntimeObservedV1::Unmanaged => Recipient::NotHere,
    })
}
