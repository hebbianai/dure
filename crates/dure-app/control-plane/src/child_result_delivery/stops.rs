//! Evidence for a quiet stop. A delivery poll can miss a whole turn, so
//! neither the last poll nor a finished turn alone proves the child rested.

use super::*;
use dure_app::{
    AgentRuntimeSelectionV1, AgentSpawnJournalStore, AgentTimelineCursorV1, ClientOutboxStateV1,
};
use hmux_client::ManagedStopQuiescenceFence;

/// An explicit close can still go ahead without an observation. Only a
/// linked Run needs the additional Host inspection and fenced stop.
async fn has_parent(state: &ServiceState, agent: &AgentIdV1) -> bool {
    matches!(state.store.agent_spawn_receipt_by_agent_id(agent).await,
        Ok(Some(receipt)) if LinkedParent::of(&receipt.plan.request).is_some())
}

/// The marker is valid only if the Host stops at the accompanying fence.
pub(crate) async fn resting_terminal(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Option<(ManagedStopQuiescenceFence, String)> {
    if !has_parent(state, &source.agent_id).await {
        return None;
    }
    let inspection = inspect_terminal(state, source, authority).await.ok()??;
    idle_stop(&inspection)
}

pub(super) fn idle_stop(
    inspection: &HmuxSessionInspection,
) -> Option<(ManagedStopQuiescenceFence, String)> {
    if inspection.controller_input_pending != Some(false)
        || classify(inspection) != Some(ChildOutcomeV1::TurnCompleted)
    {
        return None;
    }
    Some((
        inspection.managed_stop_quiescence_fence().ok()?,
        outcome_marker(
            ChildOutcomeV1::TurnCompleted,
            &inspection.terminal_epoch,
            inspection,
        ),
    ))
}

pub(crate) struct RestingChat {
    cursor: AgentTimelineCursorV1,
    marker: String,
}

/// The close has blocked new commands on this binding. Read the committed
/// conversation here, before stopping its provider can end an active turn.
pub(crate) async fn resting_chat(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Option<RestingChat> {
    if !has_parent(state, &binding.agent_id).await {
        return None;
    }
    let (page, outcome) = read_chat(state, binding).await.ok()??;
    outcome
        .filter(|o| o.outcome == ChildOutcomeV1::TurnCompleted)
        .map(|o| RestingChat {
            cursor: page.final_cursor,
            marker: o.marker,
        })
}

impl RestingChat {
    /// A command already in flight can still change the conversation.
    /// Keep the turn only if the same runtime stopped at the same cursor.
    pub(crate) async fn confirm(
        self,
        state: &ServiceState,
        binding: &AgentInteractionBindingV1,
    ) -> Option<String> {
        let (page, outcome) = read_chat(state, binding).await.ok()??;
        (page.final_cursor == self.cursor && outcome?.marker == self.marker).then_some(self.marker)
    }
}

/// Check the durable recipient records, including when this is the first
/// poll after restart. A queued Chat notice can still be dropped, and a
/// result left for another computer may never reach the parent.
pub(super) async fn already_reported(
    state: &ServiceState,
    run: &OperationIdV1,
    parent: &LinkedParent,
    close: &OperationIdV1,
    interface: AgentInterface,
) -> Result<bool, BackendDispatchError> {
    let unavailable = |_| BackendDispatchError::from("child_result_message_unavailable");
    let resting = state
        .store
        .resting_turn_at_close(close)
        .await
        .map_err(unavailable)?;
    let Some(turn) = resting.as_deref() else {
        return Ok(false);
    };
    let heard = match parent {
        LinkedParent::Here(parent) => {
            let message = interaction_id(run, parent, turn);
            if state
                .store
                .orchestration_message_read(&message)
                .await
                .map_err(unavailable)?
            {
                Some(turn.to_owned())
            } else {
                state
                    .store
                    .child_result_notice(run)
                    .await
                    .map_err(unavailable)?
                    .and_then(|part| part.heard_turn)
            }
        }
        LinkedParent::Client(parent) => {
            let entry = client_entry_id(run, parent, turn);
            let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
            state
                .store
                .client_outbox_status(&entry, now)
                .await
                .map_err(unavailable)?
                .filter(|status| status.state == ClientOutboxStateV1::Delivered)
                .map(|_| turn.to_owned())
        }
    };
    Ok(quiet_stop(interface, resting.as_deref(), heard.as_deref()))
}

/// A terminal's turn count increases only within its own epoch. Chat row
/// IDs are opaque, so a closed conversation proves only an exact match.
fn quiet_stop(interface: AgentInterface, resting: Option<&str>, heard: Option<&str>) -> bool {
    let (Some(resting), Some(heard)) = (resting, heard) else {
        return false;
    };
    if resting == heard {
        return true;
    }
    fn terminal(marker: &str) -> Option<(&str, u64)> {
        let (epoch, count) = marker.strip_prefix("turn_completed:")?.rsplit_once(':')?;
        Some((epoch, count.parse().ok()?))
    }
    interface == AgentInterface::Terminal
        && matches!((terminal(resting), terminal(heard)),
            (Some((epoch, count)), Some((other, told))) if epoch == other && told > count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_only_after_the_parent_heard_at_least_the_resting_turn_in_its_epoch() {
        let quiet = |resting, heard| quiet_stop(AgentInterface::Terminal, resting, heard);
        let turn = Some("turn_completed:epoch:9");
        let later = Some("turn_completed:epoch:10");
        assert!(quiet(turn, turn));
        assert!(quiet(turn, later));
        assert!(!quiet(later, turn));
        assert!(!quiet(turn, Some("turn_completed:other:10")));
        assert!(!quiet(None, turn));
        assert!(!quiet(turn, None));
        assert!(!quiet(None, None));
        assert!(!quiet_stop(AgentInterface::Chat, turn, later));
    }
}
