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
    ClientLinkDeliveryOutcomeV1, ClientLinkDeliveryV1, ClientLinkScopeV1, ClientOutboxContentV1,
    ClientOutboxEntryV1, ClientOutboxOutcomeV1, ClientOutboxRecipientV1, DomainStore,
};
use tokio::time::Instant;

use super::budget::Budgets;
use super::link::Gate;
use super::message::{EntryKey, Kind, frame, frame_child_result, remote_sender, waiting_patterns};
use crate::ServiceState;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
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
pub(super) const MAX_UNREAD_PER_RECIPIENT: u32 = 32;

/// How far back an unread Message counts: one left in a Session that ended
/// stops holding the next back after this.
pub(super) const UNREAD_COUNTS_FOR_MS: i64 = 24 * 60 * 60 * 1000;

/// Queued inputs of one kind from one profile at which a Chat agent's next
/// of that kind waits.
pub(super) const MAX_QUEUED_PER_RECIPIENT: u32 = 2;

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

    /// Its key, read over `profile_id`. A relay's is the same over every
    /// profile that reads its outbox, so it goes to the backend it names once.
    pub(crate) fn key(&self, profile_id: &str) -> EntryKey {
        if self.relayed_to().is_some() {
            EntryKey::of_relay(&self.epoch, &self.entry_id)
        } else {
            EntryKey::of(profile_id, &self.epoch, &self.entry_id)
        }
    }

    /// The profile of the backend a relay is for.
    pub(crate) fn relayed_to(&self) -> Option<&str> {
        match &self.entry.as_deref()?.recipient {
            ClientOutboxRecipientV1::Relay(relay) => Some(&relay.profile_id),
            _ => None,
        }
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
    /// The consent it was read under changed: nothing more is delivered
    /// under it.
    Stop,
}

/// Who an entry's recipient is here.
enum Recipient {
    Agent(AgentIdV1),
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
    // Read again, after a restart or a report that didn't arrive: what was
    // decided stands.
    match state.store.client_link_delivery(key.digest()).await {
        Ok(Some(decided)) => return Decision::Settle(outcome(decided.outcome)),
        Ok(None) => {}
        Err(_) => return retry(None, RETRY),
    }
    // Delivered before what became of it was kept: whichever inbox it went
    // to, it isn't given again.
    match state
        .store
        .client_link_message_exists(&key.interaction_prefix(), &key.input_prefix())
        .await
    {
        Ok(true) => {
            return keep(state, consent, &key, ClientLinkDeliveryOutcomeV1::Delivered).await;
        }
        Ok(false) => {}
        Err(_) => return retry(None, RETRY),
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
            budgets,
            waiting,
            now,
        )
        .await;
    }
    let kind = Kind::of(entry);
    let recipient = match &held.recipient {
        Some(recipient) => recipient.clone(),
        None => match find(state, consent, entry).await {
            Ok(Recipient::Agent(agent_id)) => agent_id,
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
    held.recipient = Some(recipient.clone());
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
    let parent = ChildParent::Agent {
        agent_id: recipient.clone(),
        session: None,
    };
    let inbox = match AgentInbox::of(state, &parent).await {
        Ok(Some(inbox)) => inbox,
        // It can never receive again.
        Ok(None) => {
            return keep(
                state,
                consent,
                &key,
                ClientLinkDeliveryOutcomeV1::NotDelivered,
            )
            .await;
        }
        // Stopped, changing runtime, or its Session is gone for now.
        Err(_) => return retry(Some(lane), RECHECK),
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
    let (interactions, (input_prefix, input_suffix)) =
        waiting_patterns(&consent.profile_id, &recipient, kind);
    match state
        .store
        .client_link_waiting(
            &interactions,
            (&input_prefix, &input_suffix),
            now_ms.saturating_sub(UNREAD_COUNTS_FOR_MS),
        )
        .await
    {
        Ok((unread, queued))
            if unread < MAX_UNREAD_PER_RECIPIENT && queued < MAX_QUEUED_PER_RECIPIENT => {}
        Ok(_) => return retry(Some(lane), RECHECK),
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
    let given = inbox
        .deliver(
            state,
            InboxMessage {
                ids: key.ids_for(&recipient, kind),
                title,
                markdown,
                from: Some(InteractionSender::remote(remote_sender(
                    &consent.profile_id,
                    &entry.sender,
                ))),
                hearing: Hearing::OwnTurn,
                chat_notice: matches!(entry.content, ClientOutboxContentV1::Message { .. }),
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

/// Reports `held` as not delivered without trying it: its lane already has
/// as many held as one may, or a newer result of the same Run is held.
pub(crate) async fn refuse(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    held: &Held,
) -> Decision {
    let key = held.key(&consent.profile_id);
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
/// computer recorded it for this profile and the backend it expects: only
/// when the result comes from that Run's child and names that agent by
/// Agent ID, and while that agent runs or can resume. The parent is never
/// looked for by name, so a parent that ended or was replaced, by an agent
/// of the same name or not, hears nothing.
async fn recorded_parent(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    entry: &ClientOutboxEntryV1,
    operation_id: &dure_app::OperationIdV1,
) -> Result<Recipient, ()> {
    let Some(run) = state
        .store
        .client_link_run(
            &consent.profile_id,
            &consent.destination.backend_id,
            operation_id,
        )
        .await
        .map_err(|_| ())?
    else {
        return Ok(Recipient::NotHere);
    };
    let fits = entry.sender.agent_id == run.child_agent_id
        && entry.recipient == ClientOutboxRecipientV1::AgentId(run.parent_agent_id.clone());
    if !fits {
        return Ok(Recipient::NotHere);
    }
    reachable(state, run.parent_agent_id).await
}

/// The agent the remote names, as this computer finds it: an exact Agent ID
/// first, then the one agent with that name, only among agents that run or
/// can resume, and only those the consent opens up. `Err` when the store
/// can't be read now.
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
    if let Ok(agent_id) = AgentIdV1::new(named.clone())
        && let Recipient::Agent(agent_id) = reachable_in_scope(state, consent, agent_id).await?
    {
        return Ok(Recipient::Agent(agent_id));
    }
    let named = state.store.agents_named(named).await.map_err(|_| ())?;
    // A full page: more may share the name, which names none of them.
    if named.len() >= CLIENT_LINK_MAX_AGENTS_NAMED_V1 {
        return Ok(Recipient::NotHere);
    }
    let mut found = Vec::new();
    for record in named {
        if let Recipient::Agent(agent_id) =
            reachable_in_scope(state, consent, record.agent_id).await?
        {
            found.push(agent_id);
        }
    }
    Ok(match found.as_slice() {
        [agent_id] => Recipient::Agent(agent_id.clone()),
        _ => Recipient::NotHere,
    })
}

/// `agent_id`, while it runs or can resume and the consent opens it up.
async fn reachable_in_scope(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    agent_id: AgentIdV1,
) -> Result<Recipient, ()> {
    let in_scope = match consent.scope {
        ClientLinkScopeV1::Any => true,
        ClientLinkScopeV1::Introduced => state
            .store
            .client_link_introduced(
                &consent.profile_id,
                &consent.destination.backend_id,
                &agent_id,
            )
            .await
            .map_err(|_| ())?,
    };
    if !in_scope {
        return Ok(Recipient::NotHere);
    }
    reachable(state, agent_id).await
}

/// `agent_id`, while it runs or can resume.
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
    let observed = {
        let _guard = state.agent_operations.acquire(&agent_id).await;
        read_locked(state, &agent_id).await.map_err(|_| ())?
    };
    let reachable = match observed {
        AgentRuntimeObservedV1::Stable { .. } | AgentRuntimeObservedV1::Transitioning { .. } => {
            true
        }
        AgentRuntimeObservedV1::Closed { owner, .. } => owner.admits_successor(),
        AgentRuntimeObservedV1::Unmanaged => false,
    };
    Ok(if reachable {
        Recipient::Agent(agent_id)
    } else {
        Recipient::NotHere
    })
}
