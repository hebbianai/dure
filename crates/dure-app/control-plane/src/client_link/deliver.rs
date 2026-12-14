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
//! The profile's budget was spent when the entry was read. Each message
//! given spends its recipient's; while that is spent, or the recipient has
//! enough waiting from this profile, or can't receive now, the entry is
//! held.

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
use super::message::{EntryKey, frame, sender_label, waiting_patterns};
use crate::ServiceState;
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::capability_wire::clock;
use crate::child_result_delivery::ChildParent;

/// How long an entry held for a reason no budget names waits before it is
/// tried again: its recipient can't receive now, or has enough waiting.
pub(crate) const RECHECK: Duration = Duration::from_secs(30);

/// How long a store or clock failure holds an entry.
const RETRY: Duration = Duration::from_secs(5);

/// Unread inbox Messages from one profile at which an agent's next waits.
const MAX_UNREAD_PER_RECIPIENT: u32 = 32;

/// How far back an unread Message counts: one left in a Session that ended
/// stops holding the next back after this.
const UNREAD_COUNTS_FOR_MS: i64 = 24 * 60 * 60 * 1000;

/// Queued inputs from one profile at which a Chat agent's next waits.
const MAX_QUEUED_PER_RECIPIENT: u32 = 2;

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

/// What became of one held entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Decision {
    /// Decided: report it to the remote.
    Settle(ClientOutboxOutcomeV1),
    /// Held until `until`. `recipient` names the agent it waits for, whose
    /// later entries wait behind it.
    Wait {
        recipient: Option<AgentIdV1>,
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
    /// can resume; or a name several share.
    NotHere,
}

/// Decides `held`, read under `consent` at its gate's `generation`. An
/// entry for a recipient in `waiting`, which an earlier entry already waits
/// for, waits behind it until that one may go.
pub(crate) async fn decide(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    (gate, generation): (&Gate, u64),
    held: &mut Held,
    budgets: &Mutex<Budgets>,
    waiting: &HashMap<AgentIdV1, Instant>,
    now: Instant,
) -> Decision {
    let retry = |recipient: Option<AgentIdV1>, after: Duration| Decision::Wait {
        recipient,
        until: now + after,
    };
    if let Some(recipient) = &held.recipient
        && let Some(until) = waiting.get(recipient)
    {
        return Decision::Wait {
            recipient: Some(recipient.clone()),
            until: *until,
        };
    }
    let key = EntryKey::of(&consent.profile_id, &held.epoch, &held.entry_id);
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
    let recipient = match &held.recipient {
        Some(recipient) => recipient.clone(),
        None => match resolve(state, consent, &entry.recipient).await {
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
    if let Some(until) = waiting.get(&recipient) {
        return Decision::Wait {
            recipient: Some(recipient),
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
        Err(_) => return retry(Some(recipient), RECHECK),
    };
    let ready = lock(budgets).recipient_ready_at(&recipient, now);
    if ready > now {
        return Decision::Wait {
            recipient: Some(recipient),
            until: ready,
        };
    }
    let Ok(now_ms) = clock() else {
        return retry(Some(recipient), RETRY);
    };
    let (interactions, (input_prefix, input_suffix)) =
        waiting_patterns(&consent.profile_id, &recipient);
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
        Ok(_) => return retry(Some(recipient), RECHECK),
        Err(_) => return retry(Some(recipient), RETRY),
    }
    let ClientOutboxContentV1::Message { text } = &entry.content;
    let (title, markdown) = frame(&consent.profile_id, &entry.sender.agent_id, text);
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
                ids: key.ids_for(&recipient),
                title,
                markdown,
                from: Some(sender_label(&consent.profile_id)),
                hearing: Hearing::OwnTurn,
            },
        )
        .await;
    if given.is_err() {
        return retry(Some(recipient), RECHECK);
    }
    lock(budgets).spend_recipient(&recipient, now);
    let decided = keep(state, consent, &key, ClientLinkDeliveryOutcomeV1::Delivered).await;
    drop(open);
    decided
}

/// Reports `held` as not delivered without trying it: its recipient already
/// has as many held as one agent may.
pub(crate) async fn refuse(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    held: &Held,
) -> Decision {
    let key = EntryKey::of(&consent.profile_id, &held.epoch, &held.entry_id);
    keep(
        state,
        consent,
        &key,
        ClientLinkDeliveryOutcomeV1::NotDelivered,
    )
    .await
}

fn lock(budgets: &Mutex<Budgets>) -> std::sync::MutexGuard<'_, Budgets> {
    budgets.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps what became of the entry and settles it as kept: the first outcome
/// kept stands. If it can't be kept, the entry is held, and is decided
/// again from what the store holds.
async fn keep(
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
