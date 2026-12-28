//! Per-message progress from the existing inbox, input effects and replies.
//! Nothing here records another delivery or read state.
use dure_app::{
    AgentIdV1, AgentTimelineItemBodyV1, AgentTimelineMessageRoleV1, AgentTimelinePageV1,
    AgentTimelineToolStateV1, AgentTurnEffectStateV1, waiting_prompts,
};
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
        let answered = seq <= reply.answered
            && update.is_none_or(|u| {
                reply.posted > u.after
                    && current
                        .is_some_and(|d| d.state == dure_team::conversation::DeliveryState::Taken)
            });
        let mut status = if answered {
            MessageStatus::Answered
        } else if update.map_or(seq <= reply.read, |u| u.read) {
            MessageStatus::Read
        } else {
            MessageStatus::Sent
        };
        if status == MessageStatus::Sent {
            for delivery in deliveries
                .iter()
                .filter(|delivery| delivery.seq == seq && delivery.agent == reply.agent)
            {
                if crate::agent_start::is_note_delivery(&delivery.id) {
                    continue;
                }
                let ids = mention_ids(&opened.organization, &delivery.id);
                let progress = state
                    .store
                    .orchestration_message_progress(&ids.interaction_id)
                    .await
                    .map_err(unreadable)?;
                // Admission or a PTY write is not an inbox read.
                if progress.iter().any(|entry| {
                    entry.observed_at_ms.is_some() || entry.acknowledged_at_ms.is_some()
                }) {
                    status = MessageStatus::Read;
                    break;
                }
                // Chat RPC acceptance alone may still mean queued inside the
                // provider, so acceptance without subsequent provider progress
                // stays Sent. Once the provider commits model progress in the
                // same turn after this input's sequence, the turn has read it.
                let chat = match &chat_tail {
                    Some(loaded) => loaded.as_ref(),
                    None => {
                        let loaded = load_chat_tail(state, reply.agent.as_str()).await;
                        chat_tail = Some(loaded);
                        chat_tail.as_ref().and_then(Option::as_ref)
                    }
                };
                if let Some(chat) = chat
                    && chat_input_progressed(state, chat, &ids.input_id).await?
                {
                    status = MessageStatus::Read;
                    break;
                }
            }
        }
        page.receipts.push(MessageReceipt { seq, status });
    }
    Ok(())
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
