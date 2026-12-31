//! Per-message progress from the existing inbox, input effects and replies.
//! Nothing here records another delivery or read state.
use dure_app::{
    AgentIdV1, AgentInputReceiptV1, AgentPromptStateV1, AgentQueuedTurnStateV1,
    AgentTimelineItemBodyV1, AgentTimelineMessageRoleV1, AgentTimelinePageV1,
    AgentTimelineToolStateV1, AgentTurnEffectStateV1,
};
use dure_team::conversation::{Delivery, DeliveryState};
use dure_team::host::{MessagePage, MessageReceipt, MessageStatus};

use crate::agent_conversation_outcome::{OUTCOME_TAIL_ROWS, read_tail};
use crate::run_links::{ChildRuntime, child_runtime};
use crate::team::Opened;
use crate::timeline_turns::{RowTurns, prompt_state};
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
                        || input_evidence(
                            state,
                            opened,
                            delivery,
                            tails.entry(&delivery.agent).or_default(),
                        )
                        .await
                        .is_ok_and(|evidence| evidence.read));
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
    let mut activity = None;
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
        let mut in_session = false;
        if !answered && let Some(delivery) = current {
            let evidence = match input_evidence(state, opened, delivery, &mut chat_tail).await {
                Ok(evidence) => evidence,
                Err(_) if status == MessageStatus::Sent => continue,
                Err(_) => InputEvidence::default(),
            };
            if evidence.read {
                status = MessageStatus::Read;
            }
            in_session = status == MessageStatus::Sent && evidence.active;
            activity = activity.max(evidence.activity_at_ms);
        }
        page.receipts.push(MessageReceipt {
            seq,
            status,
            in_session,
        });
    }
    super::personal_progress::annotate(state, opened, page, &reply.agent, reply.answered, activity);
    Ok(())
}

#[derive(Default)]
struct InputEvidence {
    read: bool,
    active: bool,
    activity_at_ms: Option<i64>,
}

/// Admission, a PTY write or Chat RPC acceptance alone proves no read.
async fn input_evidence(
    state: &ServiceState,
    opened: &Opened,
    delivery: &Delivery,
    chat_tail: &mut Option<Option<AgentTimelinePageV1>>,
) -> Result<InputEvidence, BackendDispatchError> {
    let initial = crate::agent_start::is_note_delivery(&delivery.id);
    let ids = mention_ids(&opened.organization, &delivery.id);
    if !initial
        && state
            .store
            .orchestration_message_progress(&ids.interaction_id)
            .await
            .map_err(unreadable)?
            .iter()
            .any(|entry| entry.observed_at_ms.is_some() || entry.acknowledged_at_ms.is_some())
    {
        return Ok(InputEvidence {
            read: true,
            ..Default::default()
        });
    }
    if chat_tail.is_none() {
        *chat_tail = Some(load_chat_tail(state, delivery.agent.as_str()).await?);
    }
    let Some(Some(chat)) = chat_tail else {
        return Ok(InputEvidence::default());
    };
    let input_id = if initial {
        let Some(start) =
            crate::agent_start::start_note(state, &chat.binding.agent_id, &delivery.id).await
        else {
            return Ok(InputEvidence::default());
        };
        let Some((_, id)) = dure_app::structured_prompt_identity(&start.operation_id) else {
            return Ok(InputEvidence::default());
        };
        id.to_string()
    } else {
        ids.input_id
    };
    let mut evidence = chat_input_evidence(state, chat, &input_id).await?;
    // The first Run note still needs its completed turn for Read.
    evidence.read &= !initial;
    Ok(evidence)
}

async fn load_chat_tail(
    state: &ServiceState,
    agent: &str,
) -> Result<Option<AgentTimelinePageV1>, BackendDispatchError> {
    let agent_id = AgentIdV1::new(agent).map_err(unreadable)?;
    let ChildRuntime::Chat(binding) = child_runtime(state, &agent_id).await? else {
        return Ok(None);
    };
    read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS)
        .await
        .map_err(unreadable)
}

async fn chat_input_evidence(
    state: &ServiceState,
    chat: &AgentTimelinePageV1,
    input_id: &str,
) -> Result<InputEvidence, BackendDispatchError> {
    let progress = read_chat_input(state, &chat.binding, input_id).await?;
    if matches!(progress.input, Some(AgentInputReceiptV1::Queued { receipt }) if receipt.state != AgentQueuedTurnStateV1::Dispatched)
    {
        return Ok(InputEvidence::default());
    }
    let Some(effect) = progress.effect else {
        return Ok(InputEvidence::default());
    };
    let intent = &effect.intent;
    if effect.state != AgentTurnEffectStateV1::Accepted
        || dure_app::agent_input_is_unanswered(effect.provider_receipt.as_ref())
        || intent.runtime != chat.binding.runtime
        || intent.interaction_session_id != chat.binding.interaction_session_id
        || effect.timeline_cursor.epoch != chat.final_cursor.epoch
        || effect.timeline_cursor.sequence > chat.final_cursor.sequence
    {
        return Ok(InputEvidence::default());
    }
    // Even a steer can be held or dropped while the turn does other work.
    // Only steps after this prompt's own take-up can count for it.
    let mut after = effect.timeline_cursor.sequence;
    let earlier;
    let rows = if chat
        .rows
        .first()
        .is_some_and(|row| row.cursor.sequence > after)
    {
        earlier = state
            .store
            .input_prompt_rows(&chat.binding, &intent.client_message_id, after)
            .await
            .map_err(unreadable)?;
        &earlier
    } else {
        &chat.rows
    };
    for row in rows.iter().rev() {
        if row.cursor.sequence < after {
            break;
        }
        if row.cursor.sequence <= chat.final_cursor.sequence
            && row.item.client_message_id.as_ref() == Some(&intent.client_message_id)
            && let Some(prompt) = prompt_state(&row.item)
        {
            if prompt != AgentPromptStateV1::Started {
                return Ok(InputEvidence::default());
            }
            after = row.cursor.sequence;
            break;
        }
    }
    let active = chat
        .active_turn
        .as_ref()
        .is_some_and(|turn| turn.turn_id == intent.turn_id)
        && state
            .agent_conversation_runtimes
            .resolve(&chat.binding)
            .is_ok();
    let mut evidence = InputEvidence {
        active,
        ..Default::default()
    };
    let turns = RowTurns::of_page(chat, Some((&intent.turn_id, &intent.client_message_id)));
    for (row, turn) in chat.rows.iter().zip(turns) {
        if row.cursor.epoch != effect.timeline_cursor.epoch
            || row.cursor.sequence <= after
            || turn.as_ref() != Some(&intent.turn_id)
        {
            continue;
        }
        let step = is_provider_turn_progress(&row.item.body);
        evidence.read |= step;
        // A tool finishing can update the activity time without proving a
        // model step after this input. Never copy a row's contents.
        if active
            && row.item.created_at_ms > 0
            && (step || matches!(row.item.body, AgentTimelineItemBodyV1::Tool { .. }))
        {
            evidence.activity_at_ms = evidence.activity_at_ms.max(Some(row.item.created_at_ms));
        }
    }
    Ok(evidence)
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
