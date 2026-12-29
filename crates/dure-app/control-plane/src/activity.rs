/// Why an exact observation is not idle. Codes are the `reasonCode` of an
/// `agent_runtime_source_busy` refusal, and of an
/// `agent_runtime_source_retained` one whose stop found the session busy;
/// clients own the guidance they show. They read the list in
/// `cli/lib/contracts/agent-busy-reasons.mjs`, which a test keeps equal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AgentBusyReason {
    /// No usable provider report: none yet, or one that cannot fence a stop.
    StateUnavailable,
    Starting,
    /// The provider reports work. Reporters without the background-work fact
    /// also report background work that outlived a turn this way.
    Working,
    /// The turn ended, but background work the provider started is running.
    BackgroundWork,
    /// The provider waits for an approval, an answer or error handling.
    AttentionRequired,
    /// The Host holds typed input that was not submitted.
    InputPending,
    /// The source changed after the caller's exact idle observation.
    ObservationChanged,
}

/// What a live provider reports doing, from either runtime mode's Host. One
/// precedence names why it is not idle, so a Terminal and a Chat session
/// refuse the same idle-only transition with the same reason.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct AgentActivityEvidence {
    pub(crate) attention_required: bool,
    /// Whether the turn ended while work the provider started is still
    /// running. `None` when the provider doesn't report it, which says
    /// nothing either way.
    pub(crate) background_work: Option<bool>,
    pub(crate) working: bool,
    pub(crate) input_pending: bool,
}

impl AgentActivityEvidence {
    /// `None` when nothing reported keeps the provider from being idle.
    pub(crate) fn busy_reason(self) -> Option<AgentBusyReason> {
        if self.attention_required {
            Some(AgentBusyReason::AttentionRequired)
        } else if self.background_work == Some(true) {
            Some(AgentBusyReason::BackgroundWork)
        } else if self.working {
            Some(AgentBusyReason::Working)
        } else if self.input_pending {
            Some(AgentBusyReason::InputPending)
        } else {
            None
        }
    }
}

impl AgentBusyReason {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::StateUnavailable => "agent_state_unavailable",
            Self::Starting => "agent_starting",
            Self::Working => "agent_working",
            Self::BackgroundWork => "agent_background_work",
            Self::AttentionRequired => "agent_attention_required",
            Self::InputPending => "controller_input_pending",
            Self::ObservationChanged => "agent_observation_changed",
        }
    }
}
