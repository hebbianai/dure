//! Which turn each row of a chat conversation belongs to.
//!
//! The other bridges name the turn on every row. Claude's names it only where
//! it starts: its end names the message that began it, and what Claude says
//! and does in between names nothing (#4743). A stored row stays as it is,
//! since a row that comes again is compared with it as a whole, so readers
//! ask here.
use dure_app::{
    AGENT_PROMPT_STATE_EVIDENCE_KIND_V1, AgentClientMessageIdV1, AgentPromptStateV1,
    AgentTimelineItemBodyV1, AgentTimelineItemDraftV1, AgentTimelineLifecycleStateV1,
    AgentTimelinePageV1, AgentTurnIdV1,
};

use crate::claude_timeline_bridge::ITEM_ID_PREFIX;

struct Running {
    turn: AgentTurnIdV1,
    began_with: Option<AgentClientMessageIdV1>,
    /// Claude holds the message that began the turn and does something of its
    /// own first, which is no part of this turn.
    held: bool,
}

/// Reads rows oldest first and says which turn each one belongs to.
#[derive(Default)]
pub(crate) struct RowTurns {
    running: Option<Running>,
}

impl RowTurns {
    /// The turn of each row of `page`. Its first rows can lie inside a turn
    /// that started before them: the one that runs, or `known`, a turn and
    /// the message that began it.
    pub(crate) fn of_page(
        page: &AgentTimelinePageV1,
        known: Option<(&AgentTurnIdV1, &AgentClientMessageIdV1)>,
    ) -> Vec<Option<AgentTurnIdV1>> {
        let starts = |item| lifecycle(item) == Some(&AgentTimelineLifecycleStateV1::TurnStarted);
        let mut rows = page.rows.iter().map(|row| &row.item);
        let active = page.active_turn.as_ref().filter(|active| {
            !rows
                .clone()
                .any(|item| starts(item) && item.turn_id.as_ref() == Some(&active.turn_id))
        });
        let before = match active {
            Some(active) => Some((&active.turn_id, &active.client_message_id)),
            // Its end is here and its start is not. An end that no start
            // explains says nothing about it.
            None => known.filter(|(_, message)| {
                let is_its_end = |item: &AgentTimelineItemDraftV1| {
                    ends(item) && item.client_message_id.as_ref() == Some(*message)
                };
                rows.find(|item| starts(item) || is_its_end(item))
                    .is_some_and(is_its_end)
            }),
        };
        let mut turns = Self {
            running: before.map(|(turn, message)| Running {
                turn: turn.clone(),
                began_with: Some(message.clone()),
                held: false,
            }),
        };
        page.rows.iter().map(|row| turns.next(&row.item)).collect()
    }

    pub(crate) fn next(&mut self, item: &AgentTimelineItemDraftV1) -> Option<AgentTurnIdV1> {
        use AgentTimelineLifecycleStateV1::{
            SessionExited, SessionFailed, TurnCanceled, TurnCompleted, TurnFailed, TurnStarted,
        };
        let running = self
            .running
            .as_mut()
            .filter(|_| item.item_id.as_str().starts_with(ITEM_ID_PREFIX));
        match lifecycle(item) {
            Some(TurnStarted) => {
                self.running = item.turn_id.clone().map(|turn| Running {
                    turn,
                    began_with: item.client_message_id.clone(),
                    held: false,
                });
                item.turn_id.clone()
            }
            Some(TurnCompleted | TurnFailed | TurnCanceled) => {
                let ended = item.turn_id.clone().or_else(|| {
                    running
                        .filter(|running| {
                            running.began_with.is_some()
                                && running.began_with == item.client_message_id
                        })
                        .map(|running| running.turn.clone())
                });
                self.running
                    .take_if(|running| ended.as_ref() == Some(&running.turn));
                ended
            }
            Some(SessionExited | SessionFailed) => {
                self.running = None;
                item.turn_id.clone()
            }
            _ => {
                let running = running.and_then(|running| {
                    if let Some(state) = prompt_state(item)
                        && running.began_with == item.client_message_id
                    {
                        running.held = state == AgentPromptStateV1::Waiting;
                    }
                    (!running.held).then(|| running.turn.clone())
                });
                item.turn_id.clone().or(running)
            }
        }
    }
}

/// Whether `item` ends a turn, however it went.
pub(crate) fn ends(item: &AgentTimelineItemDraftV1) -> bool {
    use AgentTimelineLifecycleStateV1::{TurnCanceled, TurnCompleted, TurnFailed};
    matches!(
        lifecycle(item),
        Some(TurnCompleted | TurnFailed | TurnCanceled)
    )
}

fn lifecycle(item: &AgentTimelineItemDraftV1) -> Option<&AgentTimelineLifecycleStateV1> {
    match &item.body {
        AgentTimelineItemBodyV1::Lifecycle { state, .. } => Some(state),
        _ => None,
    }
}

pub(crate) fn prompt_state(item: &AgentTimelineItemDraftV1) -> Option<AgentPromptStateV1> {
    match &item.body {
        AgentTimelineItemBodyV1::ProviderEvidence { kind, value, .. }
            if kind == AGENT_PROMPT_STATE_EVIDENCE_KIND_V1 =>
        {
            serde_json::from_value(value.get("state")?.clone()).ok()
        }
        _ => None,
    }
}
