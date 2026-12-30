//! Work's delivery lines read the launch, queue and inbox receipts that own
//! delivery. These are transient annotations on authorized pages and events,
//! never another delivery journal.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use agent_orchestration::contract::{DeliveryState as InboxState, DeliveryWakeState};
use dure_app::{
    AgentCheckpointBindingAuthorityV1, AgentClientMessageIdV1, AgentIdV1, AgentInputReceiptV1,
    AgentInteractionBindingV1, AgentQueuedTurnStateV1, AgentQueuedTurnStore,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1, AgentRuntimeTransitionStore as _,
    AgentSpawnJournalReceiptV1, AgentSpawnJournalStore as _, AgentTimelinePageV1,
    AgentTurnEffectReceiptV1, AgentTurnEffectStateV1,
};
use dure_app_sqlite::OrchestrationMessageProgressV1;
use dure_provider_profile::transcript::AntigravityWorkInputs;
use dure_team::conversation::{Delivery, DeliveryState, NotDelivered, Range};
use dure_team::host::{Answer, Event, MAX_PAGE_ITEMS, Recent, RecentPage};
use dure_team::id::{LimitKind, PrincipalId, ResourceId};
use futures_util::future::join_all;
use hmux_session_protocol::FreshPromptLetGoReason;
use tokio::time::{Instant, timeout_at};

use crate::agent_conversation_outcome::{ConversationActivity, ConversationAttention, read_tail};
use crate::agent_final_response::inspect_terminal;
use crate::agent_inbox::Attempt;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from, read_unwaited};
use crate::agent_spawn_apply::Ask;
use crate::first_prompt::FirstPrompt;
use crate::hmux_session_inspection::{AgentRuntimeAttention, AgentRuntimeState};
use crate::interaction_wake::work;
use crate::run_links::{ChildRuntime, child_runtime, observed_child};
use crate::team::{Opened, PersonalError, UNCONFIRMED};
use crate::{BackendDispatchError, ServiceState};
use crate::{agent_spawn_apply, agent_start};

use super::personal_ops::personal_error;
use super::personal_route::mention_ids;

/// An explicit queue edit or progress update should refresh Work immediately,
/// even when it removed the last input or arrived as a watch was ending.
pub(crate) async fn changed(
    state: &ServiceState,
    updates: &mut tokio::sync::watch::Receiver<i64>,
) -> Result<(), BackendDispatchError> {
    tokio::select! {
        _ = updates.changed() => Ok(()),
        changed = queued_activity(state) => changed,
    }
}

/// Waits only while the backend owns queued input. Streamed prose does not
/// refresh Work; a committed input/request change coalesces for one second.
async fn queued_activity(state: &ServiceState) -> Result<(), BackendDispatchError> {
    use crate::agent_conversation::AgentConversationNotificationKindV1 as Kind;
    use dure_app::AgentTimelineStore;
    let mut notifications = state.agent_conversations.state_notifications();
    let queued = state
        .store
        .agents_with_queued_turns()
        .await
        .map_err(unreadable)?;
    if queued.is_empty() {
        drop(notifications);
        return std::future::pending().await;
    }
    while let Ok(notification) = notifications.recv().await {
        if notification
            .kinds
            .iter()
            .all(|kind| matches!(kind, Kind::LiveText | Kind::Goal | Kind::Recovery))
        {
            continue;
        }
        if let Some(binding) = state
            .store
            .agent_interaction(&notification.interaction_session_id)
            .await
            .map_err(unreadable)?
            && queued.contains(&binding.agent_id)
        {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            return Ok(());
        }
    }
    Ok(())
}

fn unreadable(error: impl std::fmt::Display) -> BackendDispatchError {
    BackendDispatchError::from(format!("personal_delivery_read_failed: {error}"))
}

/// The stored input and its actual provider effect. A dispatched queue
/// receipt by itself is not evidence that a provider read the words.
pub(crate) struct ChatInputProgress {
    pub(crate) input: Option<AgentInputReceiptV1>,
    pub(crate) effect: Option<AgentTurnEffectReceiptV1>,
}

pub(crate) async fn read_chat_input(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
    input_id: &str,
) -> Result<ChatInputProgress, BackendDispatchError> {
    let session = &binding.interaction_session_id;
    let original = AgentClientMessageIdV1::new(input_id).map_err(unreadable)?;
    let original_effect = agent_start::delivery_effect(state, binding, &original)
        .await
        .map_err(unreadable)?;
    // A refused steer keeps its journal and queues one second ID. Read that
    // first, so a refused attempt never hides the input that still waits.
    let mut ids = Vec::new();
    if let Ok(queued) = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(input_id)) {
        ids.push(queued);
    }
    ids.push(original.clone());
    for id in ids {
        let input = state
            .store
            .inspect_agent_input(session, &id)
            .await
            .map_err(unreadable)?;
        if input.is_some() {
            // A previous backend may have queued a retry after losing the
            // acknowledgement. That waiting copy is not a confirmed refusal.
            // Keep actual delivery or withdrawal of a fallback authoritative.
            if id != original
                && matches!(&input, Some(AgentInputReceiptV1::Queued { receipt })
                    if receipt.state == AgentQueuedTurnStateV1::Queued)
                && original_effect.as_ref().is_some_and(|effect| {
                    dure_app::agent_input_is_unconfirmed(effect.provider_receipt.as_ref())
                })
            {
                let input = state
                    .store
                    .inspect_agent_input(session, &original)
                    .await
                    .map_err(unreadable)?;
                return Ok(ChatInputProgress {
                    input,
                    effect: original_effect,
                });
            }
            let effect = if id == original {
                original_effect
            } else {
                agent_start::delivery_effect(state, binding, &id)
                    .await
                    .map_err(unreadable)?
            };
            return Ok(ChatInputProgress { input, effect });
        }
    }
    Ok(ChatInputProgress {
        input: None,
        effect: None,
    })
}

/// Keep the preview and its author intact. Only what the records prove ends
/// the wait for a message that the person wrote last: it was withdrawn, its
/// agent has it, they deleted it and it is no longer on its way, or nobody
/// knows whether its agent has something they wrote since it last wrote
/// (#4301). That last one hides the others: Dure gives no such message again
/// by itself, so its row waits for the person.
///
/// A record that can't be read marks nothing on its row: that message then
/// reads as waiting, and never costs the person the list.
pub(super) async fn annotate_recent(state: &ServiceState, opened: &Opened, page: &mut RecentPage) {
    for row in &mut page.items {
        let Ok(since) = all_settled(state, opened, row).await else {
            continue;
        };
        row.messages_unconfirmed = since.unconfirmed;
        if !since.waits && !since.unconfirmed {
            row.messages_received = since.received;
            row.messages_withdrawn = !since.received;
        }
    }
}

/// What the records say of messages the person wrote.
#[derive(Default)]
struct Since {
    /// One of them still waits, or nothing proves that it doesn't.
    waits: bool,
    /// The agent has one of them. Where none waits, the rest were withdrawn.
    received: bool,
    /// Nobody knows whether the agent has one of them.
    unconfirmed: bool,
}

/// [`settled`] for all the person wrote since the last answer, newest first,
/// as far back as the first one of which nobody knows whether it arrived.
/// Only what they wrote after the agent's newest post can be such a one: a
/// turn's own reply answers no more than its turn took in, and the row
/// stopped saying it when that reply came.
async fn all_settled(
    state: &ServiceState,
    opened: &Opened,
    row: &Recent,
) -> Result<Since, BackendDispatchError> {
    let unknown = Since {
        waits: true,
        ..Since::default()
    };
    let Some(newest) = row.newest.as_ref().filter(|m| m.author == opened.person) else {
        return Ok(unknown);
    };
    let Some(agent) = row.with.iter().find_map(|party| party.agent_id.as_ref()) else {
        return Ok(unknown);
    };
    let id = AgentIdV1::new(agent.as_str()).map_err(unreadable)?;
    let check = |seqs, posted, deleted| {
        settled(state, opened, &row.conversation, &id, seqs, posted, deleted)
    };
    let stands = opened.message_stands(row.conversation.clone(), newest.seq);
    let deleted = !stands.await.map_err(personal_error)?;
    let mut since = check(vec![newest.seq], 0, deleted).await?;
    if since.unconfirmed {
        return Ok(since);
    }
    // An earlier input may still wait, need an answer, or have ended with
    // nobody knowing whether it arrived. Walk back to the last reply. One
    // they deleted on the way there may still be on its way to the agent.
    let Some(reply) = opened
        .reply_status(row.conversation.clone())
        .await
        .map_err(personal_error)?
    else {
        return Ok(unknown);
    };
    let mut end = newest.seq;
    let start = reply.answered.saturating_add(1);
    while end > start && !since.unconfirmed {
        let first = end.saturating_sub(MAX_PAGE_ITEMS as u64).max(start);
        let (standing, deleted) = opened
            .inputs_and_deleted(
                row.conversation.clone(),
                first - 1,
                Range::Before(end),
                (end - first) as usize,
            )
            .await
            .map_err(personal_error)?;
        let more = check(standing, reply.posted, false).await?;
        since.waits |= more.waits;
        since.received |= more.received;
        since.unconfirmed |= more.unconfirmed;
        if !deleted.is_empty() {
            since.waits |= check(deleted, reply.posted, true).await?.waits;
        }
        end = first;
    }
    Ok(since)
}

/// Read the original Chat input, never the retraction's own queue entry.
/// An interrupted attempt may already have reached the provider.
pub(super) async fn retracted_chat_input(
    state: &ServiceState,
    opened: &Opened,
    delivery: &Delivery,
) -> Result<Option<crate::agent_inbox::Handed>, BackendDispatchError> {
    let Some(previous) = delivery.update.as_ref().and_then(|u| u.previous.as_ref()) else {
        return Ok(None);
    };
    let agent = AgentIdV1::new(delivery.agent.as_str()).map_err(unreadable)?;
    let ids = mention_ids(&opened.organization, previous);
    match crate::agent_inbox::queued_input(state, &agent, &ids, false).await {
        Err(error) if error.code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE => {
            Ok(Some(crate::agent_inbox::Handed::Taken))
        }
        other => other,
    }
}

/// What the records say of the messages `seqs`. One whose delivery nothing
/// tells of waits, and one the person took back waits for nothing. None is
/// unconfirmed that the agent has written after: `posted` is its newest post.
///
/// Of ones the person `deleted` the row says one thing only:
/// that they wait, while the records
/// show them still on their way to the agent. That is one the route handed
/// on before it was deleted, which the agent has not taken and nobody took
/// back. Text that a terminal's Host still holds reads as given: once its
/// message is gone, no record tells it from text that was typed.
async fn settled(
    state: &ServiceState,
    opened: &Opened,
    conversation: &ResourceId,
    agent: &AgentIdV1,
    seqs: Vec<u64>,
    posted: u64,
    deleted: bool,
) -> Result<Since, BackendDispatchError> {
    let count = seqs.len();
    let deliveries = opened
        .message_deliveries(conversation.clone(), seqs)
        .await
        .map_err(personal_error)?;
    let mut since = Since {
        waits: !deleted && deliveries.len() != count,
        ..Since::default()
    };
    for delivery in deliveries {
        if delivery.agent.as_str() != agent.as_str() {
            since.waits = true;
            continue;
        }
        if deleted
            && delivery.retracted()
            && let Some(input) = retracted_chat_input(state, opened, &delivery).await?
        {
            since.waits |= input == crate::agent_inbox::Handed::Waits;
            continue;
        }
        match has(state, opened, agent, &delivery).await? {
            Has::Yes => since.received |= !deleted,
            Has::Unconfirmed => since.unconfirmed |= !deleted && delivery.seq > posted,
            // The route gives nobody a deleted message that it had not
            // handed on.
            Has::No if deleted && delivery.state != DeliveryState::Taken => {}
            Has::No => {
                let ids = mention_ids(&opened.organization, &delivery.id);
                let input = AgentClientMessageIdV1::new(ids.input_id).map_err(unreadable)?;
                let withdrawn = state.store.agent_input_withdrawn(agent, &input).await;
                since.waits |= !withdrawn.map_err(unreadable)?;
            }
        }
    }
    Ok(since)
}

/// Where the route handed a message that it took.
pub(super) enum HandedTo {
    Chat {
        taken: bool,
    },
    Inbox(Vec<OrchestrationMessageProgressV1>),
    /// Typed into a terminal that has no inbox, which keeps no other record
    /// than a notice where nobody knows whether it arrived.
    Terminal,
}

pub(super) async fn handed_to(
    state: &ServiceState,
    opened: &Opened,
    agent: &AgentIdV1,
    delivery: &Delivery,
) -> Result<HandedTo, BackendDispatchError> {
    let ids = mention_ids(&opened.organization, &delivery.id);
    let input = AgentClientMessageIdV1::new(ids.input_id).map_err(unreadable)?;
    if let Some(taken) = state
        .store
        .agent_input_taken(agent, &input)
        .await
        .map_err(unreadable)?
    {
        return Ok(HandedTo::Chat { taken });
    }
    let progress = state
        .store
        .orchestration_message_progress(&ids.interaction_id)
        .await
        .map_err(unreadable)?;
    Ok(if progress.is_empty() {
        HandedTo::Terminal
    } else {
        HandedTo::Inbox(progress)
    })
}

/// Whether the agent has a message, by the records that own its delivery,
/// also once it runs no more: a start's by its journal, a Chat's by what its
/// provider took, a terminal's by its inbox or what was typed into it.
enum Has {
    Yes,
    /// It waits, or was withdrawn.
    No,
    /// Nobody knows whether the agent has it, as the conversation says
    /// under it (`delivery.unconfirmed`).
    Unconfirmed,
}

impl Has {
    fn or_unconfirmed(has: bool, unconfirmed: bool) -> Self {
        match (has, unconfirmed) {
            (true, _) => Self::Yes,
            (false, true) => Self::Unconfirmed,
            (false, false) => Self::No,
        }
    }
}

/// [`Has`] of one message. It asks no Host.
async fn has(
    state: &ServiceState,
    opened: &Opened,
    agent: &AgentIdV1,
    delivery: &Delivery,
) -> Result<Has, BackendDispatchError> {
    if agent_start::is_note_delivery(&delivery.id) {
        let taken = delivery.state == DeliveryState::Taken
            || state
                .store
                .agent_spawn_receipt_by_agent_id(agent)
                .await
                .map_err(unreadable)?
                .is_some_and(|start| agent_spawn_apply::terminal_prompt_taken(&start, None));
        if taken {
            return Ok(Has::Yes);
        }
        return Ok(match start_prompt(state, agent, delivery).await {
            Some((_, Some(AgentTurnEffectStateV1::Uncertain))) => Has::Unconfirmed,
            Some((start, None)) if held_by_host(delivery, &start) => {
                match first_prompt_heard(state, &start).await {
                    FirstPrompt::Written => Has::Yes,
                    known if never_got(known) == Some(UNCONFIRMED) => Has::Unconfirmed,
                    _ => Has::No,
                }
            }
            _ => Has::No,
        });
    }
    // What the route hasn't handed on yet waits there.
    if delivery.state != DeliveryState::Taken {
        return Ok(Has::No);
    }
    let progress = match handed_to(state, opened, agent, delivery).await? {
        HandedTo::Chat { taken } => {
            // What the conversation says comes first. A provider that took
            // an input and ended without reading it is given it again under
            // a second ID, and what the first try proved says nothing of
            // that one (#3633).
            if chat_unconfirmed(state, opened, agent, delivery).await? {
                return Ok(Has::Unconfirmed);
            }
            return Ok(Has::or_unconfirmed(taken, false));
        }
        HandedTo::Terminal => {
            let (unconfirmed, _) = opened
                .still_unconfirmed(vec![delivery.clone()])
                .await
                .map_err(personal_error)?;
            if unconfirmed.is_empty() {
                return Ok(Has::Yes);
            }
            // The notice stands for an attempt. One that is being typed, that
            // its Host holds or that it let go for a known reason waits.
            let ids = mention_ids(&opened.organization, &delivery.id);
            let attempt = state.typed_messages.attempt(&ids.input_id);
            let unconfirmed = attempt != Attempt::Typing
                && attempt_reason(state, delivery, attempt).await == Some(UNCONFIRMED);
            return Ok(Has::or_unconfirmed(false, unconfirmed));
        }
        HandedTo::Inbox(progress) => progress,
    };
    let queues = state
        .store
        .agent_runtime_selection(agent)
        .await
        .map_err(unreadable)?
        .is_some_and(|selection| work::queues(&selection.provider_id));
    let receipts = match inbox_has(opened, delivery, queues, &progress) {
        InboxHas::Yes => return Ok(Has::Yes),
        InboxHas::No => return Ok(Has::No),
        InboxHas::Written(receipts) => receipts,
    };
    let inputs = match last_terminal(state, agent).await {
        Some((selection, authority)) => recorded_inputs(state, &selection, &authority).await,
        None => None,
    };
    // The list asks only for messages after the last answer. The record alone
    // decides those, so no row waits for a Host.
    let recorded = program_has(opened, delivery, &receipts, inputs.as_deref(), false).await;
    Ok(Has::or_unconfirmed(recorded, unconfirmed_wake(&progress)))
}

/// Whether an agent has a message, by its inbox.
enum InboxHas {
    Yes,
    No,
    /// Written under these receipts to a program that keeps a queue of its
    /// own, which can still lose it: [`program_has`] tells.
    Written(Vec<String>),
}

/// The one reading of an inbox message for a conversation and for the list.
fn inbox_has(
    opened: &Opened,
    delivery: &Delivery,
    queues: bool,
    progress: &[OrchestrationMessageProgressV1],
) -> InboxHas {
    if progress
        .iter()
        .any(|entry| entry.receipt.state != InboxState::Queued)
    {
        return InboxHas::Yes;
    }
    let wakes = progress
        .iter()
        .filter_map(|entry| Some((entry, entry.receipt.wake.as_ref()?)));
    if !queues || delivery.sender.author != opened.person {
        let mut wakes = wakes;
        return if wakes.any(|(_, wake)| wake.state == DeliveryWakeState::Triggered) {
            InboxHas::Yes
        } else {
            InboxHas::No
        };
    }
    // A definite refusal leaves the message waiting even if the agent has
    // since posted an update about something else.
    let written: Vec<_> = wakes
        .filter(|(_, wake)| {
            matches!(
                wake.state,
                DeliveryWakeState::Triggered | DeliveryWakeState::Uncertain
            ) || wake.reason_code.as_ref().is_some_and(|reason| {
                matches!(
                    reason.as_str(),
                    dure_app_sqlite::WORK_REBOUND_WAKE_REASON
                        | work::CHECK_AT_REST
                        | agent_orchestration::contract::UNCONFIRMED_WAKE_REASON
                )
            })
        })
        .map(|(entry, _)| entry.receipt.receipt_id.to_string())
        .collect();
    if written.is_empty() {
        InboxHas::No
    } else {
        InboxHas::Written(written)
    }
}

/// Whether a program with a queue of its own took one of the `receipts`
/// written to it: its conversation records the input or, where the record
/// can't tell, the agent answered since. The terminal can be `elsewhere`, in
/// another conversation now, whose inputs this record doesn't have.
async fn program_has(
    opened: &Opened,
    delivery: &Delivery,
    receipts: &[String],
    inputs: Option<&AntigravityWorkInputs>,
    elsewhere: bool,
) -> bool {
    let mut unknown = false;
    for receipt in receipts {
        let reference = crate::interaction_wake::wake_reference(receipt);
        match inputs.and_then(|inputs| inputs.recorded(reference, delivery.created_at_ms)) {
            Some(true) => return true,
            Some(false) if !elsewhere => {}
            _ => unknown = true,
        }
    }
    unknown && work::answered(opened, &delivery.conversation, delivery.seq).await
}

/// What the program of a terminal agent recorded as input.
async fn recorded_inputs(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Option<Arc<AntigravityWorkInputs>> {
    let conversation = authority.binding.provider_conversation_id.as_deref()?;
    work::inputs(state, selection, conversation).await
}

/// The terminal an agent runs in, or ran in until it was closed or rests.
async fn last_terminal(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Option<(AgentRuntimeSelectionV1, AgentCheckpointBindingAuthorityV1)> {
    let (selection, authority) = match read_unwaited(state, agent).await.ok()?.0 {
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => (*selection, *authority),
        AgentRuntimeObservedV1::Closed { close, .. } => {
            (close.intent.source, close.intent.source_authority)
        }
        AgentRuntimeObservedV1::Transitioning { transition, .. } => {
            (transition.intent.source, transition.intent.source_authority)
        }
        AgentRuntimeObservedV1::Unmanaged => return None,
    };
    match authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => Some((selection, authority)),
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. } => None,
    }
}

async fn chat_wait(
    state: &ServiceState,
    opened: &Opened,
    binding: &AgentInteractionBindingV1,
    page: Option<&AgentTimelinePageV1>,
    delivery: &Delivery,
) -> Result<Option<&'static str>, BackendDispatchError> {
    let ids = mention_ids(&opened.organization, &delivery.id);
    let progress = read_chat_input(state, binding, &ids.input_id).await?;
    // Send again is available for a lost reply, never for an open one.
    if let Some(effect) = &progress.effect {
        if effect.state == AgentTurnEffectStateV1::Prepared {
            return Ok(Some("delivery.waiting"));
        }
        if effect.state == AgentTurnEffectStateV1::Uncertain
            || dure_app::agent_input_is_unconfirmed(effect.provider_receipt.as_ref())
        {
            return Ok(Some(UNCONFIRMED));
        }
    }
    // Only a running Chat has activity that explains a queue wait.
    let Some(page) = page else { return Ok(None) };
    let waiting = match &progress.input {
        Some(AgentInputReceiptV1::Queued { receipt }) => {
            receipt.state == AgentQueuedTurnStateV1::Queued
        }
        Some(AgentInputReceiptV1::Turn { .. }) => false,
        None => false,
    };
    if !waiting
        || progress
            .effect
            .as_ref()
            .is_some_and(|effect| effect.state == AgentTurnEffectStateV1::Accepted)
    {
        return Ok(None);
    }
    let activity = ConversationActivity::from_page(page);
    Ok(Some(match activity.attention {
        ConversationAttention::ApprovalRequired => "agent.approval",
        ConversationAttention::InputRequired => "agent.question",
        _ if page.active_turn.is_some() => "agent.step",
        _ => "delivery.waiting",
    }))
}

/// Whether `delivery` is the first prompt of a terminal start whose journal
/// can't say that its agent took it. Its Host says what became of it.
fn held_by_host(delivery: &Delivery, start: &AgentSpawnJournalReceiptV1) -> bool {
    delivery.state == DeliveryState::Held
        && agent_spawn_apply::structured_binding(start).is_err()
        && !agent_spawn_apply::terminal_prompt_taken(start, None)
}

/// What became of such a prompt for a reader that asks no Host and reads no
/// conversation: the list always, and a page whose Host can't be asked. What
/// this backend heard the start's Host say for good stands. Nobody will know
/// more once that Host is gone: its agent was stopped or runs in another
/// terminal, or a Host pass read it gone. While it may run, only it can tell
/// the rest, and a watch of it that was lost proves nothing. The reply route
/// settles a prompt that the agent's conversation shows.
async fn first_prompt_heard(
    state: &ServiceState,
    start: &AgentSpawnJournalReceiptV1,
) -> FirstPrompt {
    let Some(session) = agent_spawn_apply::session_holding_prompt(start) else {
        return FirstPrompt::NotSaid;
    };
    let heard = state.first_prompts.standing(&session.terminal_epoch, None);
    if heard == FirstPrompt::Written {
        return heard;
    }
    // Another reader can hold the agent's lock: its records are read without.
    let Ok(observed) = read_from(&state.store, &start.plan.agent_id).await else {
        return FirstPrompt::NotSaid;
    };
    match observed_child(observed, false) {
        ChildRuntime::Stopped { .. } => {
            agent_spawn_apply::first_prompt_of_stopped(state, start, Ask::Nobody).await
        }
        ChildRuntime::Terminal(_, authority)
            if authority.terminal_epoch == session.terminal_epoch
                && !state.host_absences.archives(&authority) =>
        {
            match heard {
                FirstPrompt::LetGo(_) => heard,
                _ => FirstPrompt::NotSaid,
            }
        }
        ChildRuntime::Terminal(_, authority) => {
            agent_spawn_apply::first_prompt_left(state, start, &authority)
        }
        _ => FirstPrompt::NotSaid,
    }
}

/// The journal of the start whose first prompt `delivery` is, with what a
/// Chat start says of that prompt's hand-over. None where the journal owns
/// no such delivery.
async fn start_prompt(
    state: &ServiceState,
    agent: &AgentIdV1,
    delivery: &Delivery,
) -> Option<(AgentSpawnJournalReceiptV1, Option<AgentTurnEffectStateV1>)> {
    if !matches!(delivery.state, DeliveryState::Held | DeliveryState::Dropped) {
        return None;
    }
    let start = agent_start::start_note(state, agent, &delivery.id).await?;
    let prompt = agent_start::structured_prompt(state, &start).await;
    Some((start, prompt.map(|(_, _, status)| status)))
}

/// Whether the conversation says under a Chat's message that its delivery
/// could not be confirmed ([`chat_wait`]), also once its agent runs no more.
async fn chat_unconfirmed(
    state: &ServiceState,
    opened: &Opened,
    agent: &AgentIdV1,
    delivery: &Delivery,
) -> Result<bool, BackendDispatchError> {
    use dure_app::AgentTimelineStore as _;
    let chat = state.store.agent_interaction_for_agent(agent).await;
    let Some(binding) = chat.map_err(unreadable)? else {
        return Ok(false);
    };
    Ok(chat_wait(state, opened, &binding, None, delivery).await? == Some(UNCONFIRMED))
}

/// Whether a wake of the message ended with nobody knowing if the program
/// it was written to took it.
fn unconfirmed_wake(progress: &[OrchestrationMessageProgressV1]) -> bool {
    let mut wakes = progress
        .iter()
        .filter_map(|entry| entry.receipt.wake.as_ref());
    wakes.any(|wake| {
        wake.reason_code.as_ref().is_some_and(|reason| {
            reason.as_str() == agent_orchestration::contract::UNCONFIRMED_WAKE_REASON
        })
    })
}

/// Why the message waits by its inbox, with the receipts under which a
/// program that keeps a queue may have it all the same.
async fn inbox_wait(
    state: &ServiceState,
    opened: &Opened,
    delivery: &Delivery,
    event: bool,
    queues: bool,
) -> Option<(&'static str, Vec<String>)> {
    let ids = mention_ids(&opened.organization, &delivery.id);
    let progress = state
        .store
        .orchestration_message_progress(&ids.interaction_id)
        .await
        .ok()?;
    if progress.is_empty() {
        return (!event && delivery.state != DeliveryState::Taken)
            .then_some(("delivery.waiting", Vec::new()));
    }
    let receipts = match inbox_has(opened, delivery, queues, &progress) {
        InboxHas::Yes => return None,
        InboxHas::No => Vec::new(),
        InboxHas::Written(receipts) => receipts,
    };
    if queues && delivery.sender.author == opened.person {
        let reason = if unconfirmed_wake(&progress) {
            UNCONFIRMED
        } else {
            "delivery.waiting"
        };
        return Some((reason, receipts));
    }
    let mut wakes = progress.iter().map(|entry| entry.receipt.wake.as_ref());
    // On a watched post a claim can be in flight. Only an explicit
    // deferral adds a wait to the event.
    let deferred = wakes
        .all(|wake| wake.is_some_and(|wake| wake.state == DeliveryWakeState::QueuedUntilNextTurn));
    (!event || deferred).then_some(("delivery.waiting", receipts))
}

type Wait<'a> = (&'a Delivery, &'static str, Option<i64>);

/// Resolve the cheap delivery facts before asking this recipient's Host.
/// A missing Host cannot undo a known hold or a durable settlement.
pub(crate) async fn waiting<'a>(
    state: &ServiceState,
    opened: &Opened,
    agent: AgentIdV1,
    deliveries: Vec<&'a Delivery>,
    event: bool,
    waits: &mut Vec<Wait<'a>>,
) {
    let mut note = None;
    let mut ordinary = Vec::new();
    for delivery in deliveries {
        if !agent_start::is_note_delivery(&delivery.id) {
            ordinary.push(delivery);
        } else if let Some((receipt, status)) = start_prompt(state, &agent, delivery).await {
            match status {
                Some(AgentTurnEffectStateV1::Accepted) => {}
                Some(AgentTurnEffectStateV1::Failed) => {
                    waits.push((delivery, "delivery.failed", None))
                }
                Some(AgentTurnEffectStateV1::Prepared) => {
                    waits.push((delivery, "delivery.waiting", None));
                }
                Some(AgentTurnEffectStateV1::Uncertain) => {
                    waits.push((delivery, UNCONFIRMED, None))
                }
                None => {
                    if held_by_host(delivery, &receipt) {
                        note = Some((delivery, receipt));
                    }
                }
            }
        }
    }
    if note.is_none() && ordinary.is_empty() {
        return;
    }
    let (selection, authority) = match child_runtime(state, &agent).await {
        Ok(ChildRuntime::Terminal(selection, authority)) => (selection, authority),
        Ok(ChildRuntime::Chat(binding)) => {
            // On an event the message may still be on its way.
            if !event && let Ok(Some(page)) = read_tail(&state.store, &binding, 1).await {
                for delivery in ordinary {
                    if let Ok(Some(reason)) =
                        chat_wait(state, opened, &binding, Some(&page), delivery).await
                    {
                        waits.push((delivery, reason, None));
                    }
                }
            }
            return;
        }
        Ok(status @ (ChildRuntime::Stopped { .. } | ChildRuntime::Changing)) => {
            use dure_app::{AgentInteractionProfileV1, AgentTimelineStore as _};
            if matches!(status, ChildRuntime::Stopped { .. })
                && let Some((delivery, receipt)) = &note
            {
                let known =
                    agent_spawn_apply::first_prompt_of_stopped(state, receipt, Ask::Host).await;
                if let Some(reason) = never_got(known) {
                    waits.push((*delivery, reason, None));
                }
            }
            // Unobserved Work receipts still wait in the inbox across
            // the gap before a resume.
            let selection = state.store.agent_runtime_selection(&agent).await;
            if !event
                && let Ok(Some(selection)) = selection
                && selection.interaction_profile == AgentInteractionProfileV1::StructuredProtocol
            {
                let chat = state.store.agent_interaction_for_agent(&agent).await;
                if let Ok(Some(binding)) = chat {
                    for delivery in ordinary {
                        if let Ok(Some(reason)) =
                            chat_wait(state, opened, &binding, None, delivery).await
                        {
                            waits.push((delivery, reason, None));
                        }
                    }
                }
            } else if let Some((selection, authority)) = last_terminal(state, &agent).await
                && work::queues(&selection.provider_id)
            {
                let inputs = recorded_inputs(state, &selection, &authority).await;
                for delivery in ordinary {
                    if let Some((reason, receipts)) =
                        inbox_wait(state, opened, delivery, event, true).await
                        && !program_has(opened, delivery, &receipts, inputs.as_deref(), false).await
                    {
                        waits.push((delivery, reason, None));
                    }
                }
            }
            return;
        }
        _ => return,
    };
    // Only the terminal's own waits depend on its current activity.
    let terminal_from = waits.len();
    if let Some((delivery, _)) = &note {
        waits.push((*delivery, "delivery.waiting", None));
    }
    let mut pending = Vec::new();
    let queues = work::queues(&selection.provider_id);
    for delivery in ordinary {
        if let Some((reason, receipts)) = inbox_wait(state, opened, delivery, event, queues).await {
            waits.push((delivery, reason, None));
            if !receipts.is_empty() {
                pending.push((delivery, receipts));
            }
        }
    }
    if waits.len() == terminal_from {
        return;
    }
    let host = inspect_terminal(state, &selection, &authority)
        .await
        .ok()
        .flatten();
    if !pending.is_empty() {
        let inputs = recorded_inputs(state, &selection, &authority).await;
        let elsewhere = host
            .as_ref()
            .and_then(|host| host.provider_conversation_identity.as_ref())
            .is_some_and(|identity| {
                authority.binding.provider_conversation_id.as_deref()
                    != Some(identity.conversation_id.as_str())
            });
        for (delivery, receipts) in pending {
            if program_has(opened, delivery, &receipts, inputs.as_deref(), elsewhere).await {
                waits.retain(|(item, _, _)| item.id != delivery.id);
            }
        }
    }
    if let Some(host) = host.as_ref()
        && let Some(runtime) = host.agent_runtime_state.as_ref()
    {
        let reason = terminal_wait_reason(runtime);
        let until_ms = if reason == "delivery.limit_menu"
            && waits[terminal_from..]
                .iter()
                .any(|(_, why, _)| *why != UNCONFIRMED)
        {
            match crate::now_ms() {
                Ok(now) => {
                    crate::limit_menu::waiting_reset_for_agent(state, &agent, &selection, host, now)
                        .await
                }
                Err(_) => None,
            }
        } else {
            None
        };
        for (_, why, until) in &mut waits[terminal_from..] {
            if *why != UNCONFIRMED {
                *why = reason;
                *until = until_ms;
            }
        }
    }
    let Some((delivery, receipt)) = note else {
        return;
    };
    // The prompt can be visible while its first turn is still running.
    // Only the reply route settles the delivery. Where the Host can't be
    // asked, the page says what the list says.
    let known = match host.as_ref() {
        Some(host) => {
            agent_spawn_apply::first_prompt_on(state, &receipt, &selection, &authority, Some(host))
                .await
        }
        None => first_prompt_heard(state, &receipt).await,
    };
    if known == FirstPrompt::Written {
        waits.retain(|(item, _, _)| item.id != delivery.id);
    } else if let Some(reason) = never_got(known) {
        for (item, why, until) in waits.iter_mut() {
            if item.id == delivery.id {
                *why = reason;
                *until = None;
            }
        }
    }
}

/// What a note says whose agent never got it, or of which nobody knows.
fn never_got(known: FirstPrompt) -> Option<&'static str> {
    match known {
        FirstPrompt::LetGo(reason) => Some(let_go_reason(reason)),
        FirstPrompt::Unknown => Some(UNCONFIRMED),
        FirstPrompt::NotSaid | FirstPrompt::Held | FirstPrompt::Written => None,
    }
}

/// Why its agent never got a first prompt the agent's Host held, as clients
/// read it on the message (`team.notDelivered.*`).
fn let_go_reason(reason: FreshPromptLetGoReason) -> &'static str {
    match reason {
        FreshPromptLetGoReason::PersonPrompt => "delivery.person_prompt",
        FreshPromptLetGoReason::AgentExited => "delivery.agent_exited",
        FreshPromptLetGoReason::WriteFailed => "delivery.write_failed",
        FreshPromptLetGoReason::Unknown => UNCONFIRMED,
    }
}

/// Whether the delivery's agent has run nowhere else since `terminal_epoch`.
/// After a move to another account or a restart, why the old terminal let a
/// message go says nothing of the agent that runs now.
async fn still_runs_in(state: &ServiceState, delivery: &Delivery, terminal_epoch: &str) -> bool {
    let Ok(agent) = AgentIdV1::new(delivery.agent.as_str()) else {
        return false;
    };
    match child_runtime(state, &agent).await {
        Ok(ChildRuntime::Terminal(_, authority)) => authority.terminal_epoch == terminal_epoch,
        Ok(ChildRuntime::Stopped { .. }) => true,
        _ => false,
    }
}

/// Of the deliveries a stored attempt stands for: those that ended without
/// the agent's receipt, with what is known of them, and those that still
/// wait, as they are being typed or were refused.
///
/// A Host acceptance can outlive the workspace it was meant to settle.
/// After replacement only the stored attempt and the agent's answer remain.
async fn attempted(
    state: &ServiceState,
    opened: &Opened,
    conversation: ResourceId,
    attempts: Vec<Delivery>,
) -> Result<(Vec<(Delivery, &'static str)>, Vec<Delivery>), PersonalError> {
    let attempt = |delivery: &Delivery| {
        let ids = mention_ids(&opened.organization, &delivery.id);
        state.typed_messages.attempt(&ids.input_id)
    };
    let (mut waiting, mut ended) = (Vec::new(), Vec::new());
    for delivery in attempts {
        match attempt(&delivery) {
            Attempt::Typing => waiting.push(delivery),
            Attempt::Accepted => {}
            Attempt::Held | Attempt::LetGo(_) | Attempt::Unknown => ended.push(delivery),
        }
    }
    if ended.is_empty() {
        return Ok((Vec::new(), waiting));
    }
    if let Some(reply) = opened.reply_status(conversation).await? {
        ended.retain(|item| item.agent != reply.agent || !reply.answers(item.seq, Some(item)));
    }
    let (uncertain, cleared) = opened.still_unconfirmed(ended).await?;
    // Its notice went with a refusal, or with an acceptance since.
    waiting.extend(
        cleared
            .into_iter()
            .filter(|delivery| attempt(delivery) != Attempt::Accepted),
    );
    let mut told = Vec::new();
    for delivery in uncertain {
        if let Some(reason) = attempt_reason(state, &delivery, attempt(&delivery)).await {
            told.push((delivery, reason));
        }
    }
    Ok((told, waiting))
}

/// What a stored attempt whose notice still stands says of its delivery, for
/// a conversation and for the list. Nothing once its Host accepted it.
async fn attempt_reason(
    state: &ServiceState,
    delivery: &Delivery,
    attempt: Attempt,
) -> Option<&'static str> {
    Some(match attempt {
        Attempt::Accepted => return None,
        Attempt::Held => "delivery.waiting",
        Attempt::LetGo(why) if still_runs_in(state, delivery, &why.terminal_epoch).await => {
            let_go_reason(why.reason)
        }
        Attempt::LetGo(_) | Attempt::Typing | Attempt::Unknown => UNCONFIRMED,
    })
}

/// Takes the stored attempts out of `notices`: whom each was made for.
fn take_attempts(notices: &mut Vec<NotDelivered>) -> Vec<PrincipalId> {
    let mut attempts = Vec::new();
    notices.retain(|notice| {
        let attempt = notice.limit.as_str() == UNCONFIRMED;
        if attempt {
            attempts.push(notice.agent.clone());
        }
        !attempt
    });
    attempts
}

fn notice(agent: &PrincipalId, reason: &str, until_ms: Option<i64>) -> Option<NotDelivered> {
    Some(NotDelivered {
        agent: agent.clone(),
        limit: LimitKind::new(reason).ok()?,
        until_ms,
    })
}

/// A repeated post is answered with the notices its message has. An attempt
/// is told there only where a page tells it.
pub(super) async fn posted(
    state: &ServiceState,
    opened: &Opened,
    conversation: ResourceId,
    seq: u64,
    notices: &mut Vec<NotDelivered>,
) {
    let attempts = take_attempts(notices);
    if attempts.is_empty() {
        return;
    }
    let Ok(mut found) = opened
        .message_deliveries(conversation.clone(), vec![seq])
        .await
    else {
        return;
    };
    found.retain(|item| attempts.contains(&item.principal));
    if let Ok((ended, _)) = attempted(state, opened, conversation, found).await {
        notices.extend(
            ended
                .iter()
                .filter_map(|(item, reason)| notice(&item.principal, reason, None)),
        );
    }
}

/// A deleted message starts no later turn. What still waits of it in the
/// queue of an agent's conversation is taken back, as the person's "take
/// back" does, whatever its delivery says by now: the route may be handing
/// it on. What a turn took and typed text are past taking back, and stay as
/// they are. In a Session's inbox the message says only that it was taken
/// back from then on. Where a take-back fails, the list's row goes on
/// saying that the message waits.
pub(super) async fn deleted(
    state: &ServiceState,
    opened: &Opened,
    conversation: ResourceId,
    seq: u64,
) {
    let Ok((withdraw, retractions)) = opened.deleted_deliveries(conversation, seq).await else {
        return;
    };
    let mut touched = !withdraw.is_empty();
    for delivery in &withdraw {
        let Ok(agent) = AgentIdV1::new(delivery.agent.as_str()) else {
            continue;
        };
        let ids = mention_ids(&opened.organization, &delivery.id);
        let _ = crate::agent_inbox::withdraw_all(state, &agent, &ids, true).await;
    }
    for mut retraction in retractions {
        while matches!(
            retracted_chat_input(state, opened, &retraction).await,
            Ok(Some(crate::agent_inbox::Handed::Withdrawn))
        ) {
            if opened.unqueue(retraction.clone()).await.is_err() {
                break;
            }
            touched = true;
            let Ok(Some(next)) = opened.delivery_by_id(retraction.id.clone()).await else {
                break;
            };
            if next.state != DeliveryState::Pending {
                break;
            }
            retraction = next;
        }
    }
    if touched {
        // A row may have read its wait while the queue still held it.
        state.phone_hub.personal_progress.invalidate();
    }
}

pub(crate) async fn annotate(
    state: &ServiceState,
    opened: &Opened,
    answer: &mut Answer,
    budget: Duration,
) {
    // A search shows where words were said, not how a message was delivered.
    if let Answer::Found(found) = answer {
        for hit in &mut found.hits {
            hit.not_delivered.clear();
        }
        return;
    }
    let deadline = Instant::now() + budget;
    let event = matches!(answer, Answer::Watched(_));
    // A watch can replay a post and edits of the same message across a
    // page read. Give every copy the same annotation, scoped by conversation.
    let mut messages: Vec<_> = match answer {
        Answer::Messages(page) => page.messages.iter_mut().collect(),
        Answer::Watched(watched) => watched
            .events
            .iter_mut()
            .filter_map(|event| match event {
                Event::Posted(message) | Event::Edited(message) | Event::Deleted(message) => {
                    Some(message)
                }
                _ => None,
            })
            .collect(),
        _ => return,
    };
    // A stored notice records an attempt, not necessarily an unknown
    // result. Never expose it verbatim, even if a lookup times out.
    let mut by_conversation = BTreeMap::<_, (Vec<_>, BTreeSet<_>)>::new();
    for message in &mut messages {
        if message.deleted_at_ms.is_some() {
            message.not_delivered.clear();
            continue;
        }
        let (seqs, attempts) = by_conversation
            .entry(message.conversation.clone())
            .or_default();
        let seq = message.seq;
        seqs.push(seq);
        let made = take_attempts(&mut message.not_delivered);
        attempts.extend(made.into_iter().map(|agent| (seq, agent)));
    }
    let mut deliveries = Vec::new();
    let mut ended = Vec::new();
    for (conversation, (seqs, attempts)) in by_conversation {
        let found = match timeout_at(
            deadline,
            opened.message_deliveries(conversation.clone(), seqs),
        )
        .await
        {
            Ok(Ok(found)) => found,
            Ok(Err(_)) => continue,
            Err(_) => break,
        };
        if attempts.is_empty() {
            deliveries.extend(found);
            continue;
        }
        let (typed, ordinary): (Vec<_>, Vec<_>) = found
            .into_iter()
            .partition(|item| attempts.contains(&(item.seq, item.principal.clone())));
        deliveries.extend(ordinary);
        let check = attempted(state, opened, conversation, typed);
        if let Ok(Ok((unknown, waiting))) = timeout_at(deadline, check).await {
            ended.extend(unknown);
            deliveries.extend(waiting);
        }
    }
    let mut recipients = BTreeMap::<_, Vec<_>>::new();
    for delivery in &deliveries {
        if (matches!(
            delivery.state,
            DeliveryState::Pending | DeliveryState::Held | DeliveryState::Taken
        ) || delivery.state == DeliveryState::Dropped
            && agent_start::is_note_delivery(&delivery.id))
            && let Ok(agent) = AgentIdV1::new(delivery.agent.as_str())
        {
            recipients.entry(agent).or_default().push(delivery);
        }
    }
    // One lookup per recipient, all sharing the same deadline, including
    // when a watch already spent most of the client's budget listening.
    let lookups = recipients.into_iter().map(|(agent, items)| async move {
        // Keep the journal and inbox waits already found if the Host stalls.
        let mut waits = Vec::new();
        let _ = timeout_at(
            deadline,
            waiting(state, opened, agent, items, event, &mut waits),
        )
        .await;
        waits
    });
    let attempts = ended.iter().map(|(item, reason)| (item, *reason, None));
    for (delivery, reason, until_ms) in
        attempts.chain(join_all(lookups).await.into_iter().flatten())
    {
        for message in messages.iter_mut().filter(|message| {
            message.deleted_at_ms.is_none()
                && message.conversation == delivery.conversation
                && message.seq == delivery.seq
                && !message
                    .not_delivered
                    .iter()
                    .any(|entry| entry.agent == delivery.principal)
        }) {
            message
                .not_delivered
                .extend(notice(&delivery.principal, reason, until_ms));
        }
    }
}

/// Why a terminal agent's inbox wake has not been accepted yet. Background work
/// running beside a ready prompt (`background_work: true`) is not a foreground
/// step, so it never claims the agent is mid-step (`agent.step`).
fn terminal_wait_reason(runtime: &AgentRuntimeState) -> &'static str {
    match runtime.attention {
        AgentRuntimeAttention::ApprovalRequired => "agent.approval",
        AgentRuntimeAttention::InputRequired => "agent.question",
        _ if runtime.limit_menu_open() => "delivery.limit_menu",
        _ if runtime.is_turn_running() => "agent.step",
        _ => "delivery.waiting",
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::terminal_wait_reason;
    use crate::hmux_session_inspection::AgentRuntimeState;
    use serde_json::json;

    fn runtime(activity: &str, attention: &str, background_work: bool) -> AgentRuntimeState {
        serde_json::from_value(json!({
            "terminal_epoch": "terminal-epoch-1",
            "revision": "3",
            "observed_through_output_seq": "9",
            "turn_completed_count": "1",
            "source": "provider_event",
            "lifecycle": "running",
            "activity": activity,
            "attention": attention,
            "attention_id": (attention != "none").then_some("att-1"),
            "background_work": background_work,
        }))
        .unwrap()
    }

    #[test]
    fn terminal_wait_reason_distinguishes_foreground_steps_from_background_work() {
        assert_eq!(
            terminal_wait_reason(&runtime("working", "none", false)),
            "agent.step"
        );
        assert_eq!(
            terminal_wait_reason(&runtime("working", "none", true)),
            "delivery.waiting"
        );
        assert_eq!(
            terminal_wait_reason(&runtime("waiting", "none", false)),
            "delivery.waiting"
        );
        assert_eq!(
            terminal_wait_reason(&runtime("waiting", "approval_required", false)),
            "agent.approval"
        );
        assert_eq!(
            terminal_wait_reason(&runtime("waiting", "input_required", false)),
            "agent.question"
        );
        let limit_menu: AgentRuntimeState = serde_json::from_value(json!({
            "terminal_epoch": "terminal-epoch-1",
            "revision": "3",
            "observed_through_output_seq": "9",
            "turn_completed_count": "1",
            "source": "provider_event",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "error",
            "attention_id": "att-1",
            "background_work": false,
            "limit_menu_since_unix_ms": 1_000,
        }))
        .unwrap();
        assert_eq!(terminal_wait_reason(&limit_menu), "delivery.limit_menu");
    }
}
