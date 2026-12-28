use crate::local_protocol::{AgentIdentitySource, AgentProvider};
use std::time::Instant;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentIdentityObservation {
    pub agent: Option<AgentProvider>,
    pub source: AgentIdentitySource,
    /// Until when a finding of no agent stays current. Process inspection
    /// sets it from its own interval and the age of the process table it
    /// read. A finding without it, or one past it, cannot ground an agent's
    /// claim to the program status reported before the agent was seen to
    /// start.
    pub current_until: Option<Instant>,
    /// A launcher establishes identity before the provider can take input.
    pub(super) requires_editor: bool,
}

impl AgentIdentityObservation {
    #[must_use]
    pub fn process_inspection(agent: Option<AgentProvider>) -> Self {
        Self {
            agent,
            source: AgentIdentitySource::ProcessInspection,
            current_until: None,
            requires_editor: false,
        }
    }

    #[must_use]
    pub fn managed_launch(agent: AgentProvider) -> Self {
        Self {
            requires_editor: true,
            ..Self::process_inspection(Some(agent))
        }
    }

    #[must_use]
    pub fn current_until(self, deadline: Instant) -> Self {
        Self {
            current_until: Some(deadline),
            ..self
        }
    }
}
