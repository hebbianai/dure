//! Evidence for a quiet stop. A delivery poll can miss a whole turn, so
//! neither the last poll nor a finished turn alone proves the child rested.

use super::*;
use crate::hmux_build_info::confirms_stop;
use crate::structured_provider_runtime::{StopAuthority, StructuredStop};
use dure_app::{
    AgentRuntimeSelectionV1, AgentSpawnJournalStore, AgentTimelineCursorV1, ClientOutboxStateV1,
};
use dure_app_sqlite::{RestingTurn, StopRequester};
use hmux_client::ManagedStopQuiescenceFence;

/// An explicit close can still go ahead without an observation. Only a
/// linked Run needs the additional Host inspection and fenced stop.
async fn parent_of(
    state: &ServiceState,
    agent: &AgentIdV1,
) -> Option<(OperationIdV1, LinkedParent)> {
    let receipt = state
        .store
        .agent_spawn_receipt_by_agent_id(agent)
        .await
        .ok()??;
    let parent = LinkedParent::of(&receipt.plan.request)?;
    Some((receipt.operation_id, parent))
}

/// The marker is valid only if the Host stops at the accompanying fence.
pub(crate) async fn resting_terminal(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Option<(ManagedStopQuiescenceFence, RestingTurn)> {
    let (run, parent) = parent_of(state, &source.agent_id).await?;
    let inspection = inspect_terminal(state, source, authority).await.ok()??;
    let (fence, turn) = idle_stop(&inspection)?;
    if !confirms_stop(state, &inspection.host_build_version).await {
        return None;
    }
    let heard_turn = heard_at_stop(state, &run, &parent, &turn).await;
    Some((fence, RestingTurn { turn, heard_turn }))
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
    resting: RestingTurn,
}

/// The close has blocked new commands on this binding. Read the committed
/// conversation here, before stopping its provider can end an active turn.
pub(crate) async fn resting_chat(
    state: &ServiceState,
    binding: &AgentInteractionBindingV1,
) -> Option<RestingChat> {
    let (run, parent) = parent_of(state, &binding.agent_id).await?;
    // Work its provider started that still runs keeps it from resting, as
    // background work on a Host does (`idle_stop`).
    let ChatReading { page, outcome, .. } = read_chat(state, binding, true).await.ok()??;
    let turn = outcome
        .filter(|o| o.outcome == ChildOutcomeV1::TurnCompleted)?
        .marker;
    let heard_turn = heard_at_stop(state, &run, &parent, &turn).await;
    Some(RestingChat {
        cursor: page.final_cursor,
        resting: RestingTurn { turn, heard_turn },
    })
}

impl RestingChat {
    /// A command already in flight can still change the conversation.
    /// Keep the turn only if the same runtime stopped at the same cursor.
    pub(crate) async fn confirm(
        self,
        state: &ServiceState,
        binding: &AgentInteractionBindingV1,
        stopped: &StructuredStop,
    ) -> Option<RestingTurn> {
        if stopped.outcome != hmux_client::ManagedStopOutcome::Stopped {
            return None;
        }
        match stopped.authority.as_ref()? {
            StopAuthority::Host { build_version } => {
                if !confirms_stop(state, build_version).await {
                    return None;
                }
            }
            StopAuthority::CloudBackend => {}
        }
        // The stop ended whatever work its provider had started.
        let ChatReading { page, outcome, .. } = read_chat(state, binding, false).await.ok()??;
        (page.final_cursor == self.cursor && outcome?.marker == self.resting.turn)
            .then_some(self.resting)
    }
}

/// Read the existing recipient records at the stop boundary. A queued
/// result may be dropped, or only reach the parent after the stop.
async fn heard_at_stop(
    state: &ServiceState,
    run: &OperationIdV1,
    parent: &LinkedParent,
    turn: &str,
) -> Option<String> {
    match parent {
        LinkedParent::Here(parent) => {
            let message = interaction_id(run, parent, turn);
            if state
                .store
                .orchestration_message_read(&message)
                .await
                .ok()?
            {
                Some(turn.to_owned())
            } else {
                state.store.child_result_notice(run).await.ok()??.heard_turn
            }
        }
        LinkedParent::Client(parent) => {
            let entry = client_entry_id(run, parent, turn);
            let status = state
                .store
                .client_outbox_status(&entry, now_ms().ok()?)
                .await
                .ok()??;
            (status.state == ClientOutboxStateV1::Delivered).then(|| turn.to_owned())
        }
    }
}

/// Why a stop at rest is no news to the parent: it heard the turn the child
/// rested after, it ordered the stop itself, or its policy reports no turns,
/// so it chose not to hear of a child that rests (#4626). None when the parent
/// is to be told.
pub(super) async fn quiet_stop(
    state: &ServiceState,
    run: &OperationIdV1,
    child: &AgentIdV1,
    parent: &LinkedParent,
    close: &OperationIdV1,
    interface: AgentInterface,
    turns_reported: bool,
) -> Result<Option<Observation>, BackendDispatchError> {
    let unavailable = |_| BackendDispatchError::from("child_result_message_unavailable");
    let resting = state
        .store
        .resting_turn_at_close(close)
        .await
        .map_err(unavailable)?;
    let quiet = match resting {
        Some(resting) if heard_rest(interface, Some(&resting)) => {
            resting.heard_turn.map(Observation::QuietStop)
        }
        Some(resting) if stopped_by_parent(state, child, parent, close).await? => {
            Some(Observation::QuietStop(resting.turn))
        }
        Some(_) if !turns_reported => Some(Observation::HeldStop),
        Some(_) | None => None,
    };
    if quiet.is_none() {
        return Ok(None);
    }
    if let LinkedParent::Client(parent) = parent {
        let now = now_ms().map_err(|_| BackendDispatchError::from("backend_clock_invalid"))?;
        state
            .store
            .client_outbox_withdraw_child_result(parent, run, now)
            .await
            .map_err(unavailable)?;
    }
    Ok(quiet)
}

async fn stopped_by_parent(
    state: &ServiceState,
    child: &AgentIdV1,
    parent: &LinkedParent,
    close: &OperationIdV1,
) -> Result<bool, BackendDispatchError> {
    let unavailable = |_| BackendDispatchError::from("child_result_message_unavailable");
    let Some(requester) = state
        .store
        .stopped_by_at_close(close)
        .await
        .map_err(unavailable)?
    else {
        return Ok(false);
    };
    match (parent, requester) {
        (
            LinkedParent::Here(ChildParent::Agent { agent_id, .. }),
            StopRequester::Agent { agent_id: by },
        ) => Ok(*agent_id == by),
        (
            LinkedParent::Here(
                ChildParent::Agent {
                    session: Some(session),
                    ..
                }
                | ChildParent::Session(session),
            ),
            StopRequester::Session {
                session_id,
                workspace_id,
            },
        ) => Ok(session.session_id == session_id && session.workspace_id == workspace_id),
        (
            LinkedParent::Here(ChildParent::Session(session)),
            StopRequester::Agent { agent_id: by },
        ) => Ok(session_lead(&state.store, session, child).await?.as_ref() == Some(&by)),
        (
            LinkedParent::Client(parent),
            StopRequester::Client {
                client_id,
                agent_id,
            },
        ) => Ok(parent.client_id == client_id && parent.agent_id == agent_id),
        _ => Ok(false),
    }
}

/// A terminal's turn count increases only within its own epoch. Chat row
/// IDs are opaque, so a closed conversation proves only an exact match.
fn heard_rest(interface: AgentInterface, evidence: Option<&RestingTurn>) -> bool {
    let Some(RestingTurn {
        turn: resting,
        heard_turn: Some(heard),
    }) = evidence
    else {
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

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_only_after_the_parent_heard_at_least_the_resting_turn_in_its_epoch() {
        let quiet = |turn: &str, heard: Option<&str>| {
            heard_rest(
                AgentInterface::Terminal,
                Some(&RestingTurn {
                    turn: turn.into(),
                    heard_turn: heard.map(str::to_owned),
                }),
            )
        };
        let turn = "turn_completed:epoch:9";
        let later = "turn_completed:epoch:10";
        assert!(quiet(turn, Some(turn)));
        assert!(quiet(turn, Some(later)));
        assert!(!quiet(later, Some(turn)));
        assert!(!quiet(turn, Some("turn_completed:other:10")));
        assert!(!quiet(turn, None));
        assert!(!heard_rest(AgentInterface::Terminal, None));
        assert!(!heard_rest(
            AgentInterface::Chat,
            Some(&RestingTurn {
                turn: turn.into(),
                heard_turn: Some(later.into())
            })
        ));
    }
}
