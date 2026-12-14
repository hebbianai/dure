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
//! Each entry read spends the profile's budget, whatever becomes of it, and
//! each message given spends its recipient's. While either is spent, or the
//! recipient has enough waiting from this profile, or can't receive now,
//! the entry is held.

use std::collections::HashSet;
use std::time::Duration;

use dure_app::{
    AgentIdV1, ClientLinkConsentV1, ClientLinkDeliveryOutcomeV1, ClientLinkDeliveryV1,
    ClientLinkScopeV1, ClientOutboxContentV1, ClientOutboxEntryV1, ClientOutboxOutcomeV1,
    ClientOutboxRecipientV1, DomainStore,
};
use tokio::time::Instant;

use super::budget::Budgets;
use super::message::{EntryKey, frame, waiting_patterns};
use crate::ServiceState;
use crate::agent_inbox::{AgentInbox, Hearing};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::capability_wire::clock;
use crate::child_result_delivery::ChildParent;

/// How long a held entry waits before it is tried again, when nothing else
/// says when.
pub(crate) const RECHECK: Duration = Duration::from_secs(5);

/// Unread inbox Messages from one profile at which an agent's next waits.
const MAX_UNREAD_PER_RECIPIENT: u32 = 32;

/// Queued inputs from one profile at which a Chat agent's next waits.
const MAX_QUEUED_PER_RECIPIENT: u32 = 2;

/// An entry as a link holds it until it is decided.
#[derive(Clone, Debug)]
pub(crate) enum Held {
    /// An entry this computer reads.
    Entry {
        epoch: String,
        entry: Box<ClientOutboxEntryV1>,
    },
    /// An entry with an ID this computer reads, and nothing else it does.
    Unreadable { epoch: String, entry_id: String },
}

impl Held {
    pub(crate) fn entry_id(&self) -> &str {
        match self {
            Self::Entry { entry, .. } => &entry.entry_id,
            Self::Unreadable { entry_id, .. } => entry_id,
        }
    }

    fn epoch(&self) -> &str {
        match self {
            Self::Entry { epoch, .. } | Self::Unreadable { epoch, .. } => epoch,
        }
    }

    /// Whether the remote no longer hands it out.
    pub(crate) fn expired(&self, now_ms: i64) -> bool {
        match self {
            Self::Entry { entry, .. } => entry.expires_at_ms <= now_ms,
            Self::Unreadable { .. } => false,
        }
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
}

/// Who an entry's recipient is here.
enum Recipient {
    Agent(AgentIdV1),
    /// No agent here the consent opens up by that name or ID, that runs or
    /// can resume; or a name several share.
    NotHere,
}

/// Decides `held`, read under `consent`. An entry for a recipient in
/// `waiting`, which an earlier entry already waits for, waits behind it.
pub(crate) async fn decide(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    held: &Held,
    budgets: &mut Budgets,
    waiting: &HashSet<AgentIdV1>,
    now: Instant,
) -> Decision {
    let key = EntryKey::of(
        &consent.profile_id,
        &consent.consent_id,
        held.epoch(),
        held.entry_id(),
    );
    let retry = |recipient| Decision::Wait {
        recipient,
        until: now + RECHECK,
    };
    // Read again, after a restart or a report that didn't arrive: what was
    // decided stands.
    match state.store.client_link_delivery(key.digest()).await {
        Ok(Some(decided)) => return Decision::Settle(outcome(decided.outcome)),
        Ok(None) => {}
        Err(_) => return retry(None),
    }
    let ready = budgets.profile_ready_at(now);
    if ready > now {
        return Decision::Wait {
            recipient: None,
            until: ready,
        };
    }
    // Delivered before what became of it was kept: whichever inbox it went
    // to, it isn't given again.
    match state
        .store
        .client_link_message_exists(&key.interaction_prefix(), &key.input_prefix())
        .await
    {
        Ok(true) => {
            budgets.spend_profile(now);
            return decided(state, consent, &key, ClientLinkDeliveryOutcomeV1::Delivered).await;
        }
        Ok(false) => {}
        Err(_) => return retry(None),
    }
    let Held::Entry { entry, .. } = held else {
        budgets.spend_profile(now);
        return decided(
            state,
            consent,
            &key,
            ClientLinkDeliveryOutcomeV1::NotDelivered,
        )
        .await;
    };
    let recipient = match resolve(state, consent, &entry.recipient).await {
        Ok(Recipient::Agent(agent_id)) => agent_id,
        Ok(Recipient::NotHere) => {
            budgets.spend_profile(now);
            return decided(
                state,
                consent,
                &key,
                ClientLinkDeliveryOutcomeV1::NotDelivered,
            )
            .await;
        }
        Err(()) => return retry(None),
    };
    if waiting.contains(&recipient) {
        return retry(Some(recipient));
    }
    let parent = ChildParent::Agent {
        agent_id: recipient.clone(),
        session: None,
    };
    let inbox = match AgentInbox::of(state, &parent).await {
        Ok(Some(inbox)) => inbox,
        // It can never receive again.
        Ok(None) => {
            budgets.spend_profile(now);
            return decided(
                state,
                consent,
                &key,
                ClientLinkDeliveryOutcomeV1::NotDelivered,
            )
            .await;
        }
        // Stopped, changing runtime, or its Session is gone for now.
        Err(_) => return retry(Some(recipient)),
    };
    let ready = budgets.recipient_ready_at(&recipient, now);
    if ready > now {
        return Decision::Wait {
            recipient: Some(recipient),
            until: ready,
        };
    }
    let (interactions, inputs) = waiting_patterns(&consent.profile_id, &recipient);
    match state
        .store
        .client_link_waiting(&interactions, &inputs)
        .await
    {
        Ok((unread, queued))
            if unread < MAX_UNREAD_PER_RECIPIENT && queued < MAX_QUEUED_PER_RECIPIENT => {}
        _ => return retry(Some(recipient)),
    }
    let ClientOutboxContentV1::Message { text } = &entry.content;
    let (title, markdown) = frame(&consent.profile_id, &entry.sender.agent_id, text);
    let given = inbox
        .deliver(
            state,
            key.ids_for(&recipient),
            title,
            markdown,
            Hearing::OwnTurn,
        )
        .await;
    if given.is_err() {
        return retry(Some(recipient));
    }
    budgets.spend_profile(now);
    budgets.spend_recipient(&recipient, now);
    decided(state, consent, &key, ClientLinkDeliveryOutcomeV1::Delivered).await
}

/// Keeps what became of the entry and settles it as kept: the first outcome
/// kept stands. If it can't be kept, the entry is held, and is decided
/// again from what the store holds.
async fn decided(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    key: &EntryKey,
    outcome_now: ClientLinkDeliveryOutcomeV1,
) -> Decision {
    let kept = match clock() {
        Ok(decided_at_ms) => {
            state
                .store
                .record_client_link_delivery(&ClientLinkDeliveryV1 {
                    digest: key.digest().to_owned(),
                    profile_id: consent.profile_id.clone(),
                    outcome: outcome_now,
                    decided_at_ms,
                })
                .await
        }
        Err(_) => {
            return Decision::Wait {
                recipient: None,
                until: Instant::now() + RECHECK,
            };
        }
    };
    match kept {
        Ok(kept) => Decision::Settle(outcome(kept.outcome)),
        Err(_) => Decision::Wait {
            recipient: None,
            until: Instant::now() + RECHECK,
        },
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
    let mut found = Vec::new();
    for record in state.store.agents_named(named).await.map_err(|_| ())? {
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
    let in_scope = match consent.scope {
        ClientLinkScopeV1::Any => true,
        ClientLinkScopeV1::Introduced => state
            .store
            .client_link_introduced(&consent.profile_id, &agent_id)
            .await
            .map_err(|_| ())?,
    };
    Ok(if reachable && in_scope {
        Recipient::Agent(agent_id)
    } else {
        Recipient::NotHere
    })
}
