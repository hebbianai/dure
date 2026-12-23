//! Work's delivery lines read the same queue and inbox receipts that own
//! delivery. These are transient annotations on an authorized message page,
//! never another delivery journal.

use std::collections::{BTreeMap, BTreeSet};

use agent_orchestration::contract::{DeliveryState as InboxState, DeliveryWakeState};
use dure_app::{
    AgentClientMessageIdV1, AgentIdV1, AgentInputReceiptV1, AgentInteractionBindingV1,
    AgentQueuedTurnStateV1, AgentQueuedTurnStore, AgentTimelinePageV1, AgentTurnEffectReceiptV1,
    AgentTurnEffectStateV1,
};
use dure_team::conversation::{Delivery, DeliveryState, NotDelivered};
use dure_team::host::{MessagePage, RecentPage};
use dure_team::id::HomeId;

use crate::agent_conversation_outcome::{ConversationActivity, ConversationAttention, read_tail};
use crate::agent_final_response::inspect_terminal;
use crate::hmux_session_inspection::{AgentRuntimeAttention, AgentRuntimeState};
use crate::run_links::{ChildRuntime, child_runtime};
use crate::team::Opened;
use crate::{BackendDispatchError, ServiceState};

use super::personal_ops::personal_error;
use super::personal_route::mention_ids;

/// Waits only while the backend owns queued input. Streamed prose does not
/// refresh Work; a committed input/request change coalesces for one second.
pub(crate) async fn changed(state: &ServiceState) -> Result<(), BackendDispatchError> {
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

/// Queue entries and completed turns identify the same Work message even
/// when a refused steer or an edit gave its input a new ID.
pub(super) fn includes_input(inputs: &BTreeSet<&str>, original: &str) -> bool {
    inputs.contains(original)
        || inputs.contains(dure_app::refused_steer_queue_id(original).as_str())
        || inputs
            .iter()
            .any(|input| dure_app::is_edited_input_of(input, original))
}

/// The queue receipt survives the provider stopping. Reading the stored
/// binding needs neither a live runtime nor a timeline or terminal inspection.
pub(super) async fn annotate_recent(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    page: &mut RecentPage,
) -> Result<(), BackendDispatchError> {
    use dure_app::AgentTimelineStore as _;
    for row in &mut page.items {
        let Some(newest) = row.newest.as_ref().filter(|m| m.author == opened.person) else {
            continue;
        };
        let Some(agent) = row.with.iter().find_map(|party| party.agent_id.as_ref()) else {
            continue;
        };
        let id = AgentIdV1::new(agent.as_str()).map_err(unreadable)?;
        let Some(binding) = state
            .store
            .agent_interaction_for_agent(&id)
            .await
            .map_err(unreadable)?
        else {
            continue;
        };
        let deliveries = opened
            .message_deliveries(row.conversation.clone(), vec![newest.seq])
            .await
            .map_err(personal_error)?;
        let Some(delivery) = deliveries.iter().find(|d| &d.agent == agent) else {
            continue;
        };
        let ids = mention_ids(&opened.organization, &delivery.id);
        let progress = read_chat_input(state, &binding, &ids.input_id).await?;
        if matches!(progress.input, Some(AgentInputReceiptV1::Queued { receipt })
            if receipt.state == AgentQueuedTurnStateV1::Canceled)
        {
            row.messages_withdrawn = !another_message_waits(state, opened, home, &binding).await?;
        }
    }
    Ok(())
}

/// A resent edit or an earlier message can still be waiting. Only check
/// outstanding Work deliveries, since the same queue also holds other input.
async fn another_message_waits(
    state: &ServiceState,
    opened: &Opened,
    home: &HomeId,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, BackendDispatchError> {
    let session = &binding.interaction_session_id;
    let mut page = state
        .store
        .read_queued_agent_turns(session, 0)
        .await
        .map_err(unreadable)?;
    if page.inputs.is_empty() {
        return Ok(false);
    }
    let agent = dure_team::id::AgentRef::new(binding.agent_id.as_str()).map_err(unreadable)?;
    let candidates = opened
        .reply_candidates(home.clone(), agent)
        .await
        .map_err(personal_error)?;
    let Some(first) = candidates.first() else {
        return Ok(false);
    };
    let deliveries = opened
        .message_deliveries(
            first.conversation.clone(),
            candidates.iter().map(|m| m.seq).collect(),
        )
        .await
        .map_err(personal_error)?;
    loop {
        let inputs = page
            .inputs
            .iter()
            .map(|i| i.client_message_id.as_str())
            .collect();
        if deliveries
            .iter()
            .any(|d| includes_input(&inputs, &mention_ids(&opened.organization, &d.id).input_id))
        {
            return Ok(true);
        }
        let Some(after) = page.next_after else {
            return Ok(false);
        };
        page = state
            .store
            .read_queued_agent_turns(session, after)
            .await
            .map_err(unreadable)?;
    }
}

enum Recipient {
    Chat(Box<AgentTimelinePageV1>),
    Terminal { reason: &'static str },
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
                let reason = inspection
                    .as_ref()
                    .and_then(|inspection| inspection.agent_runtime_state.as_ref())
                    .map_or("delivery.waiting", terminal_wait_reason);
                Self::Terminal { reason }
            }
            _ => Self::Unavailable,
        })
    }

    async fn waiting(
        &self,
        state: &ServiceState,
        opened: &Opened,
        delivery: &Delivery,
    ) -> Result<Option<&'static str>, BackendDispatchError> {
        let ids = mention_ids(&opened.organization, &delivery.id);
        match self {
            Self::Chat(page) => {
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
            Self::Terminal { reason } => {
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
    page: &mut MessagePage,
) -> Result<(), BackendDispatchError> {
    let Some(first) = page.messages.first() else {
        return Ok(());
    };
    let conversation = first.conversation.clone();
    let seqs = page
        .messages
        .iter()
        .filter(|message| message.deleted_at_ms.is_none())
        .map(|message| message.seq)
        .collect();
    let deliveries = opened
        .message_deliveries(conversation, seqs)
        .await
        .map_err(personal_error)?;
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
        let Some(reason) = recipients[&agent].waiting(state, opened, &delivery).await? else {
            continue;
        };
        let Some(message) = page
            .messages
            .iter_mut()
            .find(|message| message.seq == delivery.seq)
        else {
            continue;
        };
        if !message
            .not_delivered
            .iter()
            .any(|entry| entry.agent == delivery.principal)
        {
            message.not_delivered.push(NotDelivered {
                agent: delivery.principal,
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
