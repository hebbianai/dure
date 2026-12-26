//! Work's delivery lines read the launch, queue and inbox receipts that own
//! delivery. These are transient annotations on authorized pages and events,
//! never another delivery journal.

use std::collections::BTreeMap;

use agent_orchestration::contract::{DeliveryState as InboxState, DeliveryWakeState};
use dure_app::{
    AgentClientMessageIdV1, AgentIdV1, AgentInputReceiptV1, AgentInteractionBindingV1,
    AgentQueuedTurnStateV1, AgentQueuedTurnStore, AgentTimelinePageV1, AgentTurnEffectReceiptV1,
    AgentTurnEffectStateV1, WorkflowSessionGenerationV1,
};
use dure_team::conversation::{Delivery, DeliveryState, NotDelivered, Range};
use dure_team::host::{Answer, Event, MAX_PAGE_ITEMS, RecentPage};
use dure_team::id::ResourceId;

use crate::agent_conversation_outcome::{ConversationActivity, ConversationAttention, read_tail};
use crate::agent_final_response::inspect_terminal;
use crate::hmux_session_inspection::{AgentRuntimeAttention, AgentRuntimeState};
use crate::run_links::{ChildRuntime, child_runtime};
use crate::team::Opened;
use crate::{BackendDispatchError, ServiceState};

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
    let mut notifications = state.agent_conversations.notifications();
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
    let original_effect = state
        .store
        .agent_input_effect(session, &original)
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
                state
                    .store
                    .agent_input_effect(session, &id)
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

/// Keep the preview and its author intact. Only an explicit cancellation
/// can end the wait for a message that the person wrote last.
pub(super) async fn annotate_recent(
    state: &ServiceState,
    opened: &Opened,
    page: &mut RecentPage,
) -> Result<(), BackendDispatchError> {
    for row in &mut page.items {
        let Some(newest) = row.newest.as_ref().filter(|m| m.author == opened.person) else {
            continue;
        };
        let Some(agent) = row.with.iter().find_map(|party| party.agent_id.as_ref()) else {
            continue;
        };
        let Ok(id) = AgentIdV1::new(agent.as_str()) else {
            continue;
        };
        let check = |seqs| withdrawn(state, opened, &row.conversation, &id, seqs);
        if !check(vec![newest.seq]).await? {
            continue;
        }
        // An earlier input may still need an answer, even after it left
        // the queue. Walk back to the last reply only after a cancellation.
        let Some(reply) = opened
            .reply_status(row.conversation.clone())
            .await
            .map_err(personal_error)?
        else {
            continue;
        };
        let mut end = newest.seq;
        let start = reply.answered.saturating_add(1);
        while end > start {
            let first = end.saturating_sub(MAX_PAGE_ITEMS as u64).max(start);
            let earlier = opened
                .reply_inputs(
                    row.conversation.clone(),
                    first - 1,
                    Range::Before(end),
                    (end - first) as usize,
                )
                .await
                .map_err(personal_error)?;
            if !check(earlier.iter().map(|message| message.seq).collect()).await? {
                break;
            }
            end = first;
        }
        row.messages_withdrawn = end <= start;
    }
    Ok(())
}

/// An input without a queue receipt retains its original wait.
async fn withdrawn(
    state: &ServiceState,
    opened: &Opened,
    conversation: &ResourceId,
    agent: &AgentIdV1,
    seqs: Vec<u64>,
) -> Result<bool, BackendDispatchError> {
    let count = seqs.len();
    let deliveries = opened
        .message_deliveries(conversation.clone(), seqs)
        .await
        .map_err(personal_error)?;
    if deliveries.len() != count {
        return Ok(false);
    }
    for delivery in deliveries {
        if delivery.agent.as_str() != agent.as_str() {
            return Ok(false);
        }
        let ids = mention_ids(&opened.organization, &delivery.id);
        let input = AgentClientMessageIdV1::new(ids.input_id).map_err(unreadable)?;
        if !state
            .store
            .agent_input_withdrawn(agent, &input)
            .await
            .map_err(unreadable)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

enum Recipient {
    Chat(Box<AgentTimelinePageV1>),
    Terminal {
        reason: &'static str,
        turn: Option<Box<WorkflowSessionGenerationV1>>,
    },
    Unavailable,
}

impl Recipient {
    async fn read(state: &ServiceState, agent: &AgentIdV1) -> Result<Self, BackendDispatchError> {
        Ok(match child_runtime(state, agent).await? {
            ChildRuntime::Chat(binding) => match read_tail(&state.store, &binding, 1)
                .await
                .map_err(unreadable)?
            {
                Some(page) => Self::Chat(Box::new(page)),
                None => Self::Unavailable,
            },
            ChildRuntime::Terminal(selection, authority) => {
                let inspection = inspect_terminal(state, &selection, &authority).await?;
                let runtime = inspection
                    .as_ref()
                    .and_then(|host| host.agent_runtime_state.as_ref());
                let reason = runtime.map_or("delivery.waiting", terminal_wait_reason);
                // As at launch, a provider turn is positive evidence. A dialog
                // disappearing or an idle prompt alone says nothing.
                let completed = inspection
                    .as_ref()
                    .and_then(|host| host.turn_completed_count())
                    .is_some_and(|count| count > 0);
                let working = runtime
                    .is_some_and(|state| state.provider_reported() && state.is_turn_running());
                let turn = (completed || working).then(|| {
                    Box::new(WorkflowSessionGenerationV1::from_checkpoint_authority(
                        &authority,
                        &selection.provider_id,
                    ))
                });
                Self::Terminal { reason, turn }
            }
            _ => Self::Unavailable,
        })
    }

    async fn waiting(
        &self,
        state: &ServiceState,
        opened: &Opened,
        agent: &AgentIdV1,
        delivery: &Delivery,
    ) -> Result<Option<&'static str>, BackendDispatchError> {
        match self {
            Self::Chat(page) => {
                let ids = mention_ids(&opened.organization, &delivery.id);
                let progress = read_chat_input(state, &page.binding, &ids.input_id).await?;
                // A recorded input is not provider acceptance. Keep the
                // delivery notice after a crash leaves its effect uncertain.
                if progress.effect.as_ref().is_some_and(|effect| {
                    matches!(
                        effect.state,
                        AgentTurnEffectStateV1::Prepared | AgentTurnEffectStateV1::Uncertain
                    ) || dure_app::agent_input_is_unconfirmed(effect.provider_receipt.as_ref())
                }) {
                    return Ok(Some("delivery.unconfirmed"));
                }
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
            Self::Terminal { reason, turn } => {
                if let Some(taken) = crate::agent_start::terminal_note_taken(
                    state,
                    agent,
                    &delivery.id,
                    turn.as_deref(),
                )
                .await?
                {
                    return Ok((!taken).then_some(*reason));
                }
                let ids = mention_ids(&opened.organization, &delivery.id);
                let progress = state
                    .store
                    .orchestration_message_progress(&ids.interaction_id)
                    .await
                    .map_err(unreadable)?;
                // Once a wake was written or an inbox read observed it, it
                // is no longer held by delivery. Neither is called Read here.
                if progress.iter().any(|entry| {
                    entry.receipt.state != InboxState::Queued
                        || entry
                            .receipt
                            .wake
                            .as_ref()
                            .is_some_and(|wake| wake.state == DeliveryWakeState::Triggered)
                }) {
                    return Ok(None);
                }
                Ok(Some(*reason))
            }
            Self::Unavailable => Ok(None),
        }
    }
}

pub(super) async fn annotate(
    state: &ServiceState,
    opened: &Opened,
    answer: &mut Answer,
) -> Result<(), BackendDispatchError> {
    // A watch can replay a post and edits of the same message across a
    // page read. Give every copy the same annotation, scoped by conversation.
    let mut messages: Vec<_> = match answer {
        Answer::Messages(page) => page.messages.iter_mut().collect(),
        Answer::Watched(watched) => watched
            .events
            .iter_mut()
            .filter_map(|event| match event {
                Event::Posted(message) | Event::Edited(message) => Some(message),
                _ => None,
            })
            .collect(),
        _ => return Ok(()),
    };
    let mut by_conversation = BTreeMap::<_, Vec<_>>::new();
    for message in &messages {
        if message.deleted_at_ms.is_none() {
            by_conversation
                .entry(message.conversation.clone())
                .or_default()
                .push(message.seq);
        }
    }
    let mut deliveries = Vec::new();
    for (conversation, seqs) in by_conversation {
        deliveries.extend(
            opened
                .message_deliveries(conversation, seqs)
                .await
                .map_err(personal_error)?,
        );
    }
    let mut recipients = BTreeMap::new();
    for delivery in deliveries {
        if !matches!(
            delivery.state,
            DeliveryState::Pending | DeliveryState::Held | DeliveryState::Taken
        ) {
            continue;
        }
        let agent = AgentIdV1::new(delivery.agent.as_str()).map_err(unreadable)?;
        if !recipients.contains_key(&agent) {
            // A Host that cannot be reached does not stop the conversation
            // from being read, and is never proof that its process exited.
            recipients.insert(
                agent.clone(),
                Recipient::read(state, &agent)
                    .await
                    .unwrap_or(Recipient::Unavailable),
            );
        }
        let Some(reason) = recipients[&agent]
            .waiting(state, opened, &agent, &delivery)
            .await?
        else {
            continue;
        };
        for message in messages.iter_mut().filter(|message| {
            message.conversation == delivery.conversation
                && message.seq == delivery.seq
                && !message
                    .not_delivered
                    .iter()
                    .any(|entry| entry.agent == delivery.principal)
        }) {
            message.not_delivered.push(NotDelivered {
                agent: delivery.principal.clone(),
                limit: dure_team::id::LimitKind::new(reason).map_err(unreadable)?,
                until_ms: None,
            });
        }
    }
    Ok(())
}

/// Why a terminal agent's inbox wake has not been accepted yet. Background work
/// running beside a ready prompt (`background_work: true`) is not a foreground
/// step, so it never claims the agent is mid-step (`agent.step`).
fn terminal_wait_reason(runtime: &AgentRuntimeState) -> &'static str {
    match runtime.attention {
        AgentRuntimeAttention::ApprovalRequired => "agent.approval",
        AgentRuntimeAttention::InputRequired => "agent.question",
        _ if runtime.is_turn_running() => "agent.step",
        _ => "delivery.waiting",
    }
}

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
    }
}
