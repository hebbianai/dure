//! Where a provider's own record says a turn began or how it ended, for the
//! bridges that project provider snapshots into the timeline.

use dure_app::{AgentTimelineItemBodyV1, AgentTimelineLifecycleStateV1, AgentTurnFailureReasonV1};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TurnBoundary {
    Started,
    Completed,
    /// Someone stopped the turn.
    Canceled,
    /// The turn failed. Every reader of the conversation's outcome, from the
    /// desktop to a phone's alert, tells a failure only by its reason, so a
    /// bridge cannot record one without it.
    Failed(AgentTurnFailureReasonV1),
}

impl TurnBoundary {
    /// What names this boundary's row among its turn's rows, so a snapshot
    /// read again never repeats it. Timelines written before a stopped turn
    /// was told apart from a failed one hold it as a failure, so both keep
    /// that one name: reading such a turn again must not end it twice.
    pub(crate) const fn row_name(self) -> &'static str {
        match self {
            Self::Started => "TurnStarted",
            Self::Completed => "TurnCompleted",
            Self::Canceled | Self::Failed(_) => "TurnFailed",
        }
    }

    pub(crate) fn body(self) -> AgentTimelineItemBodyV1 {
        let (state, reason) = match self {
            Self::Started => (AgentTimelineLifecycleStateV1::TurnStarted, None),
            Self::Completed => (AgentTimelineLifecycleStateV1::TurnCompleted, None),
            Self::Canceled => (AgentTimelineLifecycleStateV1::TurnCanceled, None),
            Self::Failed(reason) => (AgentTimelineLifecycleStateV1::TurnFailed, Some(reason)),
        };
        AgentTimelineItemBodyV1::Lifecycle {
            state,
            detail: reason.map(|reason| reason.as_token().into()),
        }
    }
}
