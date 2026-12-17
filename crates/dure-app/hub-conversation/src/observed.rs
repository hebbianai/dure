//! What one inspection of a session's Hmux Host tells about its agent.

use dure_hub_protocol::conversation::{ConversationCursor, ConversationRefusal};
use hmux_client::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
    AgentRuntimeStateDescriptor, ProviderConversationIdentityDescriptor,
    ProviderConversationIdentitySource, SessionClass, SessionHealth,
};

/// The providers whose transcript is read for a phone and whose native agent
/// takes an existing-conversation prompt.
const CONVERSATION_PROVIDERS: [&str; 2] = ["claude", "codex"];

/// Whether a session answers conversation requests: a managed native Claude
/// Code or Codex agent. Shells and standalone sessions have no Host-observed
/// conversation and take no agent prompt.
#[must_use]
pub fn serves_conversation(session_class: &SessionClass, provider_id: &str) -> bool {
    *session_class == SessionClass::Managed && CONVERSATION_PROVIDERS.contains(&provider_id)
}

/// Name an inspection that did not observe a healthy Host.
///
/// Only an exited session is reported as not running. A probe that ran out of
/// its time, or a transport that did not answer, says nothing about the agent
/// — on a busy machine a live one does that — so it is its own, retryable
/// code.
#[must_use]
pub fn health_refusal(health: SessionHealth) -> Option<(ConversationRefusal, &'static str)> {
    match health {
        SessionHealth::Healthy => None,
        SessionHealth::Unprobed | SessionHealth::StaleTransport => Some((
            ConversationRefusal::ProbeTimeout,
            "The session's Host did not answer in time. Ask again",
        )),
        SessionHealth::IncompatibleProtocol => Some((
            ConversationRefusal::UnsupportedRuntime,
            "This session's Host cannot serve its conversation",
        )),
        SessionHealth::GenerationChanged => Some((
            ConversationRefusal::IdentityChanged,
            "The agent's process changed. Read the conversation again",
        )),
        SessionHealth::Exited => Some((ConversationRefusal::Unavailable, "The session has exited")),
    }
}

/// The Host-owned facts one answer is decided on, captured in one handshake.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservedAgent {
    pub terminal_epoch: String,
    pub conversation: Option<ObservedConversation>,
    pub runtime: Option<ObservedRuntime>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservedConversation {
    pub provider_id: String,
    pub conversation_id: String,
    /// The provider itself reported it, rather than the launch request
    /// naming it. Only such an identity admits an existing-conversation
    /// prompt.
    pub reported_by_provider: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ObservedRuntime {
    pub revision: u64,
    pub turn_completed_count: u64,
    /// A turn is running: the agent works on a prompt. Background work after
    /// a turn ended is not a turn.
    pub turn_open: bool,
    /// The provider runs and works, on a turn or on background work after it.
    pub working: bool,
    pub attention: bool,
}

impl ObservedAgent {
    /// Keep only what the Host reported for this process: a projection from
    /// another terminal epoch describes a provider that is gone.
    #[must_use]
    pub fn from_host(
        terminal_epoch: &str,
        identity: Option<&ProviderConversationIdentityDescriptor>,
        runtime: Option<&AgentRuntimeStateDescriptor>,
    ) -> Self {
        let conversation = identity
            .filter(|identity| identity.terminal_epoch == terminal_epoch)
            .map(|identity| ObservedConversation {
                provider_id: identity.provider_id.clone(),
                conversation_id: identity.conversation_id.clone(),
                reported_by_provider: identity.source
                    == ProviderConversationIdentitySource::ProviderEvent,
            });
        let runtime = runtime
            .filter(|runtime| runtime.terminal_epoch == terminal_epoch)
            .and_then(|runtime| {
                Some(ObservedRuntime {
                    revision: runtime.revision.parse().ok()?,
                    turn_completed_count: runtime.turn_completed_count.parse().ok()?,
                    turn_open: runtime.lifecycle == AgentRuntimeLifecycle::Running
                        && runtime.activity == AgentRuntimeActivity::Working
                        && !runtime.background_work,
                    working: runtime.lifecycle == AgentRuntimeLifecycle::Running
                        && runtime.activity == AgentRuntimeActivity::Working,
                    attention: runtime.attention != AgentRuntimeAttention::None
                        || runtime.attention_id.is_some(),
                })
            });
        Self {
            terminal_epoch: terminal_epoch.to_string(),
            conversation,
            runtime,
        }
    }

    /// What a session whose Host ended is read from (#844): the conversation
    /// the host recorded for its agent on that last Host generation, with no
    /// runtime. Nothing moves in it, so every read of it is whole.
    #[must_use]
    pub fn ended(terminal_epoch: &str, provider_id: &str, conversation_id: String) -> Self {
        Self {
            terminal_epoch: terminal_epoch.to_string(),
            conversation: Some(ObservedConversation {
                provider_id: provider_id.to_string(),
                conversation_id,
                // No provider reports anything once its Host ended.
                reported_by_provider: false,
            }),
            runtime: None,
        }
    }

    /// The provider and conversation the Host reports the agent on.
    #[must_use]
    pub fn conversation_ids(&self) -> Option<(&str, &str)> {
        self.conversation.as_ref().map(|conversation| {
            (
                conversation.provider_id.as_str(),
                conversation.conversation_id.as_str(),
            )
        })
    }

    /// These facts as the phone's cursor on `conversation`, before any read
    /// names a transcript position.
    pub(crate) fn cursor(&self, conversation: &ObservedConversation) -> ConversationCursor {
        ConversationCursor {
            terminal_epoch: self.terminal_epoch.clone(),
            conversation_id: conversation.conversation_id.clone(),
            turn_completed_count: self
                .runtime
                .map_or(0, |runtime| runtime.turn_completed_count),
            turn_open: self.runtime.is_some_and(|runtime| runtime.turn_open),
            runtime_revision: self.runtime.map_or(0, |runtime| runtime.revision),
            transcript: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{agent, idle_agent, reported, runtime};

    #[test]
    fn only_managed_claude_and_codex_sessions_serve_a_conversation() {
        for (provider, served) in [
            ("claude", true),
            ("codex", true),
            ("shell", false),
            ("gemini", false),
        ] {
            assert_eq!(
                serves_conversation(&SessionClass::Managed, provider),
                served,
                "{provider}"
            );
        }
        assert!(!serves_conversation(&SessionClass::Standalone, "claude"));
    }

    /// A probe that ran out of time is not a dead agent: a busy machine must
    /// not flip a live chat to "not running".
    #[test]
    fn an_unhealthy_inspection_is_named_by_what_it_proves() {
        assert_eq!(health_refusal(SessionHealth::Healthy), None);
        for (health, code) in [
            (SessionHealth::Unprobed, ConversationRefusal::ProbeTimeout),
            (
                SessionHealth::StaleTransport,
                ConversationRefusal::ProbeTimeout,
            ),
            (
                SessionHealth::IncompatibleProtocol,
                ConversationRefusal::UnsupportedRuntime,
            ),
            (
                SessionHealth::GenerationChanged,
                ConversationRefusal::IdentityChanged,
            ),
            (SessionHealth::Exited, ConversationRefusal::Unavailable),
        ] {
            assert_eq!(
                health_refusal(health).map(|(code, _)| code),
                Some(code),
                "{health:?}"
            );
        }
    }

    #[test]
    fn projections_from_another_process_are_not_this_agent() {
        let observed = ObservedAgent::from_host(
            "terminal-2",
            Some(&reported("terminal-1")),
            Some(&runtime(
                "terminal-1",
                AgentRuntimeActivity::Waiting,
                AgentRuntimeAttention::None,
            )),
        );
        assert_eq!(observed.conversation, None);
        assert_eq!(observed.runtime, None);
    }

    #[test]
    fn the_host_runtime_state_is_read_with_its_attention() {
        assert_eq!(
            idle_agent().runtime,
            Some(ObservedRuntime {
                revision: 12,
                turn_completed_count: 3,
                turn_open: false,
                working: false,
                attention: false,
            })
        );
        let approving = agent(
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::ApprovalRequired,
        );
        assert!(approving.runtime.unwrap().attention);
        assert!(approving.runtime.unwrap().turn_open);
        // Background work after a turn ended is not a running turn.
        let mut background = runtime(
            "terminal-1",
            AgentRuntimeActivity::Working,
            AgentRuntimeAttention::None,
        );
        background.background_work = true;
        let observed = ObservedAgent::from_host("terminal-1", None, Some(&background));
        assert!(!observed.runtime.unwrap().turn_open);
        assert!(observed.runtime.unwrap().working);
    }
}
