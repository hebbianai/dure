//! Per-message progress from the existing inbox, input effects and replies.
//! Nothing here records another delivery or read state.
use dure_app::{AgentIdV1, AgentTurnEffectStateV1};
use dure_team::host::{MessagePage, MessageReceipt, MessageStatus};

use crate::run_links::{ChildRuntime, child_runtime};
use crate::team::Opened;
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
    let agent_id = AgentIdV1::new(reply.agent.as_str()).map_err(unreadable)?;
    let binding = match child_runtime(state, &agent_id).await {
        Ok(ChildRuntime::Chat(binding)) => Some(binding),
        _ => None,
    };
    for seq in seqs {
        let mut status = if seq <= reply.answered {
            MessageStatus::Answered
        } else if seq <= reply.read {
            MessageStatus::Read
        } else {
            MessageStatus::Sent
        };
        if status == MessageStatus::Sent {
            for delivery in deliveries
                .iter()
                .filter(|delivery| delivery.seq == seq && delivery.agent == reply.agent)
            {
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
                }
                if let Some(binding) = &binding {
                    let progress = read_chat_input(state, binding, &ids.input_id).await?;
                    if progress.effect.is_some_and(|effect| {
                        effect.state == AgentTurnEffectStateV1::Accepted
                            && effect.intent.runtime == binding.runtime
                    }) {
                        status = MessageStatus::Read;
                    }
                }
            }
        }
        page.receipts.push(MessageReceipt { seq, status });
    }
    Ok(())
}

fn unreadable(error: impl std::fmt::Display) -> BackendDispatchError {
    personal_error(crate::team::PersonalError::Unavailable(format!(
        "the personal message receipts could not be read: {error}"
    )))
}
