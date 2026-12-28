//! Per-message progress from the existing inbox, input effects and replies.
//! Nothing here records another delivery or read state.
use dure_app::{
    AgentIdV1, AgentTimelineItemBodyV1, AgentTimelineMessageRoleV1, AgentTimelinePageV1,
    AgentTimelineToolStateV1, AgentTurnEffectStateV1, waiting_prompts,
};
use dure_team::conversation::{Delivery, DeliveryState};
use dure_team::host::{MessagePage, MessageReceipt, MessageStatus};

use crate::agent_conversation_outcome::{OUTCOME_TAIL_ROWS, read_tail};
use crate::run_links::{ChildRuntime, child_runtime};
use crate::team::Opened;
use crate::timeline_turns::RowTurns;
use crate::{BackendDispatchError, ServiceState};

use super::personal_delivery::read_chat_input;
use super::personal_ops::personal_error;
use super::personal_route::mention_ids;

pub(super) async fn annotate(
    state: &ServiceState,
    opened: &Opened,
    page: &mut MessagePage,
) -> Result<(), BackendDispatchError> {
    let Some(first) = page.messages.first() else {
        return Ok(());
    };
    let conversation = first.conversation.clone();
    // A home can take the retraction long before an agent observes it.
    // Channels and threads have no direct reply status, but use the same
    // inbox observations and provider progress as a direct message.
    let pending: Vec<_> = page
        .agent_deliveries
        .iter()
        .filter(|row| row.retraction_taken == Some(false))
        .map(|row| row.seq)
        .collect();
    if !pending.is_empty() {
        let deliveries = opened
            .message_deliveries(conversation.clone(), pending)
            .await
            .map_err(personal_error)?;
        let mut tails = std::collections::BTreeMap::new();
        for row in &mut page.agent_deliveries {
            if row.retraction_taken != Some(false) {
                continue;
            }
            let mut observed = false;
            for delivery in deliveries.iter().filter(|d| {
                d.seq == row.seq
                    && d.retracted()
                    && matches!(
                        d.state,
                        DeliveryState::Pending | DeliveryState::Held | DeliveryState::Taken
                    )
            }) {
                observed = delivery.state == DeliveryState::Taken
                    && (delivery.update.as_ref().is_some_and(|u| u.read)
                        || input_observed(
                            state,
                            opened,
                            delivery,
                            tails.entry(&delivery.agent).or_default(),
                        )
                        .await?);
                if !observed {
                    break;
                }
            }
            row.retraction_taken = Some(observed);
        }
    }
    let Some(reply) = opened
        .reply_status(conversation.clone())
        .await
        .map_err(personal_error)?
    else {
        return Ok(());
    };
    let seqs: Vec<_> = page
        .messages
        .iter()
        .filter(|message| message.author == opened.person && message.deleted_at_ms.is_none())
        .map(|message| message.seq)
        .collect();
    let deliveries = opened
        .message_deliveries(conversation, seqs.clone())
        .await
        .map_err(personal_error)?;
    let mut chat_tail: Option<Option<AgentTimelinePageV1>> = None;
    for seq in seqs {
        // A conversation-wide read or reply may belong to the old words.
        // For a revision only its own input, or an answer since, counts.
        let current = deliveries
            .iter()
            .find(|d| d.seq == seq && d.agent == reply.agent);
        let update = current.and_then(|d| d.update.as_ref());
        let answered = reply.answers(seq, current);
        let mut status = if answered {
            MessageStatus::Answered
        } else if update.map_or(seq <= reply.read, |u| u.read) {
            MessageStatus::Read
        } else {
            MessageStatus::Sent
        };
        if status == MessageStatus::Sent
            && let Some(delivery) = current
            && input_observed(state, opened, delivery, &mut chat_tail).await?
        {
            status = MessageStatus::Read;
        }
        page.receipts.push(MessageReceipt { seq, status });
    }
    Ok(())
}

/// Admission, a PTY write or Chat RPC acceptance alone proves no read.
async fn input_observed(
    state: &ServiceState,
    opened: &Opened,
    delivery: &Delivery,
    chat_tail: &mut Option<Option<AgentTimelinePageV1>>,
) -> Result<bool, BackendDispatchError> {
    if crate::agent_start::is_note_delivery(&delivery.id) {
        return Ok(false);
    }
    let ids = mention_ids(&opened.organization, &delivery.id);
    let progress = state
        .store
        .orchestration_message_progress(&ids.interaction_id)
        .await
        .map_err(unreadable)?;
    if progress
        .iter()
        .any(|entry| entry.observed_at_ms.is_some() || entry.acknowledged_at_ms.is_some())
    {
        return Ok(true);
    }
    if chat_tail.is_none() {
        *chat_tail = Some(load_chat_tail(state, delivery.agent.as_str()).await);
    }
    if let Some(Some(chat)) = chat_tail {
        return chat_input_progressed(state, chat, &ids.input_id).await;
    }
    Ok(false)
}

async fn load_chat_tail(state: &ServiceState, agent: &str) -> Option<AgentTimelinePageV1> {
    let agent_id = AgentIdV1::new(agent).ok()?;
    let ChildRuntime::Chat(binding) = child_runtime(state, &agent_id).await.ok()? else {
        return None;
    };
    read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS)
        .await
        .ok()
        .flatten()
}

async fn chat_input_progressed(
    state: &ServiceState,
    chat: &AgentTimelinePageV1,
    input_id: &str,
) -> Result<bool, BackendDispatchError> {
    let progress = read_chat_input(state, &chat.binding, input_id).await?;
    let Some(effect) = progress.effect else {
        return Ok(false);
    };
    if effect.state != AgentTurnEffectStateV1::Accepted
        || effect.intent.runtime != chat.binding.runtime
    {
        return Ok(false);
    }
    // Accepted, but Claude still holds it and does something else first.
    let intent = &effect.intent;
    if waiting_prompts(&chat.rows, chat.active_turn.as_ref()).contains(&intent.client_message_id) {
        return Ok(false);
    }
    let turns = RowTurns::of_page(chat, Some((&intent.turn_id, &intent.client_message_id)));
    Ok(chat.rows.iter().zip(&turns).any(|(row, turn)| {
        row.cursor.epoch == effect.timeline_cursor.epoch
            && row.cursor.sequence > effect.timeline_cursor.sequence
            && turn.as_ref() == Some(&intent.turn_id)
            && is_provider_turn_progress(&row.item.body)
    }))
}

fn is_provider_turn_progress(body: &AgentTimelineItemBodyV1) -> bool {
    matches!(
        body,
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            ..
        } | AgentTimelineItemBodyV1::Reasoning { .. }
            | AgentTimelineItemBodyV1::Plan { .. }
            | AgentTimelineItemBodyV1::Tool {
                state: AgentTimelineToolStateV1::Running,
                ..
            }
    )
}

fn unreadable(error: impl std::fmt::Display) -> BackendDispatchError {
    personal_error(crate::team::PersonalError::Unavailable(format!(
        "the personal message receipts could not be read: {error}"
    )))
}
