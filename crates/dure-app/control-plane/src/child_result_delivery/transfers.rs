//! Replay an unread terminal part through the ordinary destination inbox.
//! The worker can be gone, or on another turn, before the next delivery pass.
use super::*;
use dure_app_sqlite::TerminalPart;

pub(super) async fn waiting(state: &ServiceState, id: &str) -> Result<bool, BackendDispatchError> {
    state
        .store
        .child_transfer_waiting(id)
        .await
        .map_err(crate::orchestration_store_error)
}

pub(super) async fn resume(
    state: &ServiceState,
    deliveries: &mut ChildResultDeliveries,
) -> Result<(), BackendDispatchError> {
    let waiting = state
        .store
        .waiting_child_results()
        .await
        .map_err(crate::orchestration_store_error)?;
    if waiting.is_empty() {
        return Ok(());
    }
    let (links, _) = state.run_links.since(0);
    for (part, generation) in waiting {
        let Some(link) = links.iter().find(|l| l.operation_id == part.run) else {
            continue;
        };
        let routes = crate::run_links::NoticeParents::read(&state.store).await?;
        let LinkedParent::Here(parent) = routes.current(&link.agent_id, &link.parent) else {
            continue;
        };
        let Ok((recipient, _)) = recipient(state, &link.agent_id, &parent).await else {
            continue;
        };
        let Ok(Some(inbox)) = AgentInbox::waking(state, &recipient).await else {
            continue;
        };
        if part.marker.starts_with(QUIET)
            && matches!(
                &inbox,
                AgentInbox::Resting(Resting {
                    has_inbox: false,
                    ..
                })
            )
        {
            continue;
        }
        let _delivery = state.agent_manager_lock.read().await;
        let current = crate::run_links::NoticeParents::read(&state.store).await?;
        if current.current(&link.agent_id, &link.parent) != LinkedParent::Here(parent) {
            continue;
        }
        let LinkedParent::Here(original) = &link.parent else {
            continue;
        };
        if deliver(state, &part, generation, &link.agent_id, original, inbox)
            .await
            .is_err()
        {
            continue;
        }
        state
            .store
            .finish_child_transfer(&part, generation)
            .await
            .map_err(crate::orchestration_store_error)?;
        if let Some(child) = deliveries.children.get_mut(&part.run) {
            if part.outcome.is_none() {
                child.episode_handled = Some(part.marker);
                continue;
            }
            if let Some(notice) = state
                .store
                .child_result_notice(&part.run)
                .await
                .map_err(crate::orchestration_store_error)?
            {
                child.take_in(&notice);
            }
            child.delivered = Some(part.marker);
        }
    }
    Ok(())
}

async fn deliver(
    state: &ServiceState,
    part: &TerminalPart,
    generation: i64,
    child: &AgentIdV1,
    original: &ChildParent,
    inbox: AgentInbox,
) -> Result<(), BackendDispatchError> {
    let input_id = input_id(&part.run, original, &part.marker);
    if let Some(outcome) = part.outcome
        && let AgentInbox::Conversation(binding) = inbox
    {
        let update = NoticeUpdate {
            operation_id: part.run.clone(),
            heard_turn: None,
            outcome: Some(NoticeOutcome {
                earlier_input_id: input_id,
                terminal_message_id: part.outcome_id.clone(),
                old_news: false,
                marker: part.marker.clone(),
                outcome,
                agent_id: child.clone(),
                name: part.name.clone(),
                markdown: part.markdown.clone(),
            }),
        };
        let parts = crate::child_result_notices::update(state, &binding, vec![update]).await?;
        if !parts.iter().any(|p| {
            p.operation_id == part.run
                && (p.heard.as_ref() == Some(&part.marker)
                    || p.pending.as_ref().is_some_and(|q| q.marker == part.marker))
        }) {
            return Err("child_result_notice_moved_on".into());
        }
    } else {
        let input_id = match part.outcome {
            Some(_) => input_id,
            None => episode_ids(&part.run, original, &part.marker).input_id,
        };
        let message = InboxMessage {
            ids: InboxMessageIds {
                interaction_id: format!("{}.{generation}", part.outcome_id),
                input_id,
            },
            title: part.title.clone(),
            markdown: part.markdown.clone(),
            from: part
                .outcome
                .and_then(|outcome| requests::sender(child, &part.run, outcome)),
            hearing: Hearing::NextStep,
            chat_notice: None,
        };
        // A crash can leave the transfer pending after its recipient took
        // it. The next attempt might already name a different parent.
        let quiet = part.marker.starts_with(QUIET);
        if quiet && quiet_notice_taken(state, &part.outcome_id, &message.ids).await? {
            return Ok(());
        }
        inbox
            .deliver_with(
                state,
                message,
                false,
                quiet.then_some(Typing::QuietChild(&part.outcome_id)),
                None,
            )
            .await?;
    }
    Ok(())
}
