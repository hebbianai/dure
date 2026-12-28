//! Relays (#1799): a message an agent on one remote backend (A) leaves for
//! an agent on another (B), which this computer passes on under the
//! person's relay consent from A to B.
//!
//! - On B, `client_link.relay.deliver` ([`take`]) gives the message to the
//!   named agent through B's own delivery, as a message from any remote:
//!   a tracked Message with B's fixed wake for a terminal agent, input at
//!   its next step for a Chat agent, or in its next turn while the running
//!   one carries the person's message. B takes it as untrusted: it
//!   filters the text and writes the frame and who it is from itself, keys
//!   it by the relaying computer and the entry's digest there so it is
//!   given once, and keeps its own bounds on what waits for that agent. It
//!   does nothing else. It isn't consent: the computer keeps the consents,
//!   gates, budgets and bounds.
//!
//! - On this computer, a link reading A that is handed a relay entry
//!   ([`decide`]) delivers it to B over B's profile ([`RemoteInboxes`]) only
//!   while the relay consent from A to B holds, beside both profiles' own,
//!   within the relay's budgets, and holding A's, B's and the relay's gates,
//!   so a withdrawal of any of them waits for it and nothing goes after.
//!
//! A relay is given at most once while B's record of it lasts. B finds one
//! it was given before by its digest, whichever Session or conversation
//! took it, and this computer keeps the outcome as soon as B answers, so
//! only a crash between B's answer and that record makes it ask B again,
//! and B still finds it there. A message B accepted whose record on B was
//! lost could be given again.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use dure_app::{
    CLIENT_LINK_RELAY_CAPABILITY_V1, CLIENT_LINK_SCHEMA_VERSION_V1, ClientLinkConsentV1,
    ClientLinkDeliveryOutcomeV1, ClientLinkRelayDeliverV1, ClientLinkRelayEndV1,
    ClientLinkRelayOutcomeV1, ClientOutboxContentV1, ClientOutboxEntryV1, ClientOutboxOutcomeV1,
    ClientOutboxRelayV1,
};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::WIRE;
use super::deliver::{
    Decision, Held, Lane, MAX_QUEUED_PER_RECIPIENT, MAX_UNREAD_PER_RECIPIENT, RECHECK, RETRY,
    UNREAD_COUNTS_FOR_MS, keep, lock,
};
use super::link::{Boxed, Gate, LinkFailure, ProfileLink, relay_gate_key, this_client};
use super::message::{EntryKey, Kind, frame_relay, relay_source, relayed_sender, waiting_patterns};
use crate::agent_inbox::{AgentInbox, Hearing, InboxMessage, Resting, remote_notice};
use crate::capability_wire::clock;
use crate::child_result_delivery::ChildParent;
use crate::{BackendDispatchError, ServiceState};

pub(crate) const RELAY_DELIVER: &str = "client_link.relay.deliver";

/// `client_link.relay.deliver`, on B: only from a computer that links to
/// this backend, one that reads its client outbox.
pub(crate) async fn take(
    state: &ServiceState,
    request: ClientLinkRelayDeliverV1,
) -> Result<Value, BackendDispatchError> {
    request
        .validate()
        .map_err(|error| WIRE.store_error(error))?;
    let now_ms = clock()?;
    let linked = state
        .store
        .client_outbox_clients(now_ms)
        .await
        .map_err(|error| WIRE.store_error(error))?;
    if !linked
        .iter()
        .any(|client| client.client_id == request.client.client_id)
    {
        return Err(
            BackendDispatchError::terminal("client_link_relay_client_unknown")
                .with_message("no computer with that ID reads this backend's client outbox"),
        );
    }
    let outcome = deliver_here(state, &request, now_ms).await;
    Ok(json!({
        "schemaVersion": CLIENT_LINK_SCHEMA_VERSION_V1,
        "outcome": outcome,
    }))
}

async fn deliver_here(
    state: &ServiceState,
    request: &ClientLinkRelayDeliverV1,
    now_ms: i64,
) -> ClientLinkRelayOutcomeV1 {
    let client_id = &request.client.client_id;
    let key = EntryKey::relayed(client_id, &request.digest);
    // Given before, to whichever Session or conversation: not again.
    match state
        .store
        .client_link_message_exists(&key.interaction_prefix(), &key.input_prefix())
        .await
    {
        Ok(true) => return ClientLinkRelayOutcomeV1::Delivered,
        Ok(false) => {}
        Err(_) => return ClientLinkRelayOutcomeV1::Later,
    }
    let recipient = ChildParent::Agent {
        agent_id: request.agent_id.clone(),
        session: None,
    };
    let inbox = match AgentInbox::waking(state, &recipient).await {
        // A terminal without an inbox waits for one: the bounds below count
        // what waits in an inbox, and typed text leaves nothing to count.
        Ok(Some(
            AgentInbox::Terminal(_)
            | AgentInbox::Resting(Resting {
                has_inbox: false, ..
            }),
        )) => return ClientLinkRelayOutcomeV1::Later,
        Ok(Some(inbox)) => inbox,
        // No such agent here, or one that can never receive again.
        Ok(None) => return ClientLinkRelayOutcomeV1::NotHere,
        // Stopped, changing runtime, or its Session is gone for now.
        Err(_) => return ClientLinkRelayOutcomeV1::Later,
    };
    // This backend's own bounds on what waits for the agent from relays.
    let (interactions, (input_prefix, input_suffix)) =
        waiting_patterns(&relay_source(client_id), &request.agent_id, Kind::Relay);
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
        _ => return ClientLinkRelayOutcomeV1::Later,
    }
    let (title, markdown) = frame_relay(
        &request.from_profile_id,
        &request.from_agent_id,
        client_id,
        &request.text,
    );
    let from = relayed_sender(&request.from_profile_id);
    let given = inbox
        .deliver(
            state,
            InboxMessage {
                ids: key.ids_for(&request.agent_id, Kind::Relay),
                title,
                markdown,
                chat_notice: remote_notice(&from),
                from: Some(from),
                hearing: Hearing::OwnTurn,
            },
        )
        .await;
    if given.is_ok() {
        ClientLinkRelayOutcomeV1::Delivered
    } else {
        ClientLinkRelayOutcomeV1::Later
    }
}

/// What became of one relay sent to B.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Relayed {
    /// B's answer.
    Outcome(ClientLinkRelayOutcomeV1),
    /// B's profile doesn't list relays: an older backend.
    Unsupported,
    /// B couldn't be reached, refused, or answered what this computer
    /// doesn't read: tried again, within the bounds.
    Failed(LinkFailure),
}

/// Where relays go, behind a seam: tests use a fake backend.
pub(crate) trait RemoteInboxes: Send + Sync {
    /// Gives `request` to the agent it names on the backend `to` reaches,
    /// over `to`'s profile, read again: only while it points where the
    /// relay consent says and pins what it pinned.
    fn deliver<'a>(
        &'a self,
        home: &'a Path,
        to: &'a ClientLinkRelayEndV1,
        request: &'a ClientLinkRelayDeliverV1,
    ) -> Boxed<'a, Relayed>;
}

/// Relays over each profile's SSH, through `dure-backend-client`.
pub(crate) struct SshInboxes {
    pub(crate) config: dure_backend_client::RuntimeConfig,
}

/// What B answers a relay with; only the outcome is read, so a newer B may
/// say more.
#[derive(serde::Deserialize)]
struct RelayAnswerV1 {
    outcome: ClientLinkRelayOutcomeV1,
}

impl RemoteInboxes for SshInboxes {
    fn deliver<'a>(
        &'a self,
        home: &'a Path,
        to: &'a ClientLinkRelayEndV1,
        request: &'a ClientLinkRelayDeliverV1,
    ) -> Boxed<'a, Relayed> {
        Box::pin(async move {
            let link = ProfileLink::open(
                home,
                &self.config,
                &to.profile_id,
                |destination, pin| to.holds_for(destination, pin),
                CLIENT_LINK_RELAY_CAPABILITY_V1,
            )
            .await;
            let mut link = match link {
                Ok(link) => link,
                Err(LinkFailure::Unsupported) => return Relayed::Unsupported,
                Err(failure) => return Relayed::Failed(failure),
            };
            match link.exchange(RELAY_DELIVER, request, Duration::ZERO).await {
                Ok(result) => serde_json::from_value::<RelayAnswerV1>(result)
                    .map_or(Relayed::Failed(LinkFailure::Malformed), |answer| {
                        Relayed::Outcome(answer.outcome)
                    }),
                Err(failure) => Relayed::Failed(failure),
            }
        })
    }
}

/// Decides a relay `held` from the link reading `consent`'s profile (A) at
/// its gate's `generation`: to `relay`'s agent on its profile (B). It goes by
/// the relay consent for those two backends, whichever of their profiles the
/// link reads and the sender names ([`super::holding_relay`]): over the
/// profiles that one was given for, with their gates and budget.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn decide(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    (gate, generation): (&Gate, u64),
    held: &mut Held,
    key: &EntryKey,
    entry: &ClientOutboxEntryV1,
    relay: &ClientOutboxRelayV1,
    waiting: &HashMap<Lane, Instant>,
    now: Instant,
) -> Decision {
    let read_over = consent.profile_id.as_str();
    let named = relay.profile_id.as_str();
    held.recipient = Some(relay.agent_id.clone());
    let lane = Lane {
        kind: Kind::Relay,
        agent: relay.agent_id.clone(),
        on: Some(named.to_owned()),
    };
    let wait = |until: Instant| Decision::Wait {
        recipient: Some(lane.clone()),
        until,
    };
    if let Some(until) = waiting.get(&lane) {
        return wait(*until);
    }
    let not_delivered = || {
        keep(
            state,
            consent,
            key,
            ClientLinkDeliveryOutcomeV1::NotDelivered,
        )
    };
    // A relay to the backend it came from is no relay: no consent can hold
    // for it. It settles before any gate or budget is touched, so A's gate
    // is never asked for twice.
    if named == read_over {
        return not_delivered().await;
    }
    // A child's result is never relayed.
    let ClientOutboxContentV1::Message { text } = &entry.content else {
        return not_delivered().await;
    };
    // Which gates to hold is known only once the consent is.
    let given = match super::holding_relay(state, consent, named).await {
        Ok(Some(given)) => given,
        Ok(None) => return not_delivered().await,
        Err(()) => return wait(now + RETRY),
    };
    let (from, to) = (given.from.profile_id.as_str(), given.to.profile_id.as_str());
    // The relay's budget is spent on every attempt, delivered or not: it
    // bounds how often this computer reaches B for A, over whichever profile
    // it reads A.
    let budgets = state.client_links.budgets(from);
    let ready = lock(&budgets).relay_ready_at(to, now);
    if ready > now {
        return wait(ready);
    }
    let Ok(client) = this_client(state).await else {
        return wait(now + RETRY);
    };
    // The barrier: the gates of the link, of A, of B and of the relay are
    // held, taken in their sorted order as every holder of more than one takes
    // them, from the check of the relay consent to the delivery's end. A
    // withdrawal of any of them keeps its gate closed until the store changed,
    // so nothing is relayed under a consent withdrawn.
    let mut gates = vec![
        (read_over.to_owned(), Gate::clone(gate)),
        (from.to_owned(), state.client_links.gate(from)),
        (to.to_owned(), state.client_links.gate(to)),
        (
            relay_gate_key(from, to),
            state.client_links.relay_gate(from, to),
        ),
    ];
    gates.sort_by(|left, right| left.0.cmp(&right.0));
    // One read of each gate: a second read of one held, behind a writer
    // that waits for the first, would never be granted.
    gates.dedup_by(|right, left| right.0 == left.0);
    let mut open = Vec::with_capacity(gates.len());
    for (name, gate) in gates {
        open.push((name, gate.read_owned().await));
    }
    if !open
        .iter()
        .any(|(name, guard)| name == read_over && **guard == generation)
    {
        return Decision::Stop;
    }
    // Asked again now that nothing can change it: another one than before has
    // other gates.
    let relayed = match super::holding_relay(state, consent, named).await {
        Ok(Some(relayed)) if relayed.consent_id == given.consent_id => relayed,
        Ok(None) => return not_delivered().await,
        Ok(Some(_)) | Err(()) => return wait(now + RETRY),
    };
    // Each agent on B, at the place of the backend it runs on, whichever
    // profile reaches that backend and whoever relays to it.
    let backend = relayed.to.destination.clone();
    let ready = state
        .client_links
        .relay_recipients()
        .ready_at(&backend, &relay.agent_id, now);
    if ready > now {
        return wait(ready);
    }
    let untaken = || Decision::Untaken {
        recipient: Some(lane.clone()),
        until: now + RECHECK,
    };
    // Check again on the usual cadence for changed credentials or consent,
    // without spending a relay attempt or dialing during a login pause.
    if state.client_links.login_wait(&state.home, to).is_some() {
        return untaken();
    }
    lock(&budgets).spend_relay(to, now);
    let request = ClientLinkRelayDeliverV1 {
        schema_version: CLIENT_LINK_SCHEMA_VERSION_V1,
        client,
        digest: key.digest().to_owned(),
        from_profile_id: from.to_owned(),
        from_agent_id: entry.sender.agent_id.clone(),
        agent_id: relay.agent_id.clone(),
        text: text.clone(),
    };
    let started = Instant::now();
    let answer = state
        .remote_inboxes
        .deliver(&state.home, &relayed.to, &request)
        .await;
    match answer {
        Relayed::Failed(LinkFailure::LoginDenied) => {
            state.client_links.login_denied(&state.home, to)
        }
        Relayed::Outcome(_) => state.client_links.signed_in(to, started),
        _ => {}
    }
    let decided = match answer {
        Relayed::Outcome(ClientLinkRelayOutcomeV1::Delivered) => {
            state
                .client_links
                .relay_recipients()
                .spend(&backend, &relay.agent_id, now);
            keep(state, consent, key, ClientLinkDeliveryOutcomeV1::Delivered).await
        }
        Relayed::Outcome(ClientLinkRelayOutcomeV1::NotHere) => not_delivered().await,
        Relayed::Unsupported => Decision::Settle(ClientOutboxOutcomeV1::Unsupported),
        Relayed::Outcome(ClientLinkRelayOutcomeV1::Later) | Relayed::Failed(_) => untaken(),
    };
    drop(open);
    decided
}
