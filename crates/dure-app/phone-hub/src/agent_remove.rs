//! Stopping and removing an Agent from a paired phone.
//!
//! # Who answers
//!
//! When the desktop screen is attached, the hub asks it first so open panes
//! and sidebar registrations are torn down cleanly through the desktop's own
//! removal flow. If the desktop screen is closed, predates this round trip, or
//! does not present the agent (for example an unplaced headless backend agent),
//! this box's own backend handles removal directly (`AgentRemovals`), always
//! preserving workspaces and conversation history.

use super::roundtrip::{Deliver, deliver_or};
use crate::permission::PhonePermission;
use dure_hub_protocol::agent_remove::{AgentRemoveRefusal, HubAgentRemoveResult};
use dure_hub_protocol::catalog::HubCatalog;
use serde::Serialize;
use std::time::Duration;

/// How long a backend-direct removal waits for the store and runtime stop.
pub const REMOVE_BUDGET: Duration = Duration::from_secs(20);

/// What the screen is asked.
#[derive(Clone, Debug, Serialize)]
pub struct AgentRemoveRequest {
    /// The catalog row's `presentation.agent_id`.
    pub agent_id: String,
    /// Per-press idempotency key.
    pub action_id: String,
}

/// The desktop screen side of agent removal.
pub type AgentRemoveSink = dyn Deliver<AgentRemoveRequest, HubAgentRemoveResult>;

/// Round trips still waiting for the screen.
pub type PendingAgentRemove = super::roundtrip::PendingRoundTrips<HubAgentRemoveResult>;

/// The local backend side of agent removal, used when no desktop screen owns
/// the agent or when the desktop is closed.
pub trait AgentRemovals: Send + Sync {
    /// Stops and removes `agent_id` while preserving its workspace and history.
    /// Returns `None` when this backend does not own `agent_id`.
    fn remove(
        &self,
        agent_id: &str,
        action_id: &str,
        within: Duration,
        permission: &PhonePermission,
    ) -> Option<HubAgentRemoveResult>;
}

impl super::roundtrip::RoundTrip for HubAgentRemoveResult {
    const PREFIX: &'static str = "agent-remove";
    const EVENT: &'static str = "hub://agent-remove";

    fn undeliverable() -> Self {
        Self::refused(
            "Could not forward the removal request to the desktop client",
            AgentRemoveRefusal::ScreenUnreachable,
        )
    }

    fn timed_out() -> Self {
        Self::refused(
            "The desktop client did not respond in time",
            AgentRemoveRefusal::ScreenSilent,
        )
    }
}

impl super::screen_link::ScreenKind for HubAgentRemoveResult {
    fn encode_answer(&self) -> Result<Vec<u8>, dure_hub_protocol::frame::FrameError> {
        dure_hub_protocol::agent_remove::encode(self)
    }

    fn read_answer(reader: &mut impl std::io::Read) -> Option<Self> {
        dure_hub_protocol::agent_remove::read(reader).ok()
    }
}

/// Marks rows that this hub can remove for the phone (`presentation.removable`).
pub fn present(
    catalog: &mut HubCatalog,
    has_backend: bool,
    has_screen: bool,
    local: impl Fn(&str) -> bool,
) {
    if !has_backend && !has_screen {
        return;
    }
    for session in &mut catalog.sessions {
        let is_local = local(&session.box_id);
        let can_remove = (is_local && has_backend) || has_screen;
        if can_remove
            && let Some(presentation) = session.presentation.as_mut()
            && presentation.agent_id.is_some()
        {
            presentation.removable = true;
        }
    }
    for chat in &mut catalog.chat_sessions {
        let is_local = chat.mark_read && local(&chat.box_id);
        let can_remove = (is_local && has_backend) || has_screen;
        if can_remove {
            let presentation = chat.presentation.get_or_insert_default();
            if presentation.agent_id.is_none() {
                presentation.agent_id = Some(chat.agent_id.clone());
            }
            presentation.removable = true;
        }
    }
}

/// Remove the named agent. Asks the desktop screen first when attached so open
/// panes are cleaned up, falling back to this box's backend when the screen is
/// unavailable or does not present the agent.
pub fn answer(
    removals: Option<&dyn AgentRemovals>,
    sink: Option<&AgentRemoveSink>,
    agent_id: String,
    action_id: String,
    permission: &PhonePermission,
) -> HubAgentRemoveResult {
    if agent_id.trim().is_empty() || action_id.trim().is_empty() {
        return HubAgentRemoveResult::refused(
            "The request names no agent",
            AgentRemoveRefusal::InvalidRequest,
        );
    }
    if let Some(sink) = sink {
        let screen_result = deliver_or(
            Some(sink),
            AgentRemoveRequest {
                agent_id: agent_id.clone(),
                action_id: action_id.clone(),
            },
            permission,
            |_| {
                HubAgentRemoveResult::refused(
                    "This desktop cannot remove agents",
                    AgentRemoveRefusal::ScreenUnreachable,
                )
            },
        );
        if screen_result.removed {
            return screen_result;
        }
        let falls_back_to_backend = matches!(
            screen_result.code,
            Some(AgentRemoveRefusal::AgentUnknown | AgentRemoveRefusal::ScreenUnreachable)
        );
        if !falls_back_to_backend {
            return screen_result;
        }
        if let Some(removals) = removals
            && let Some(backend_result) =
                removals.remove(&agent_id, &action_id, REMOVE_BUDGET, permission)
        {
            return backend_result;
        }
        return screen_result;
    }
    if let Some(removals) = removals {
        return removals
            .remove(&agent_id, &action_id, REMOVE_BUDGET, permission)
            .unwrap_or_else(|| {
                HubAgentRemoveResult::refused(
                    "This computer has no such agent",
                    AgentRemoveRefusal::AgentUnknown,
                )
            });
    }
    HubAgentRemoveResult::refused(
        "This desktop cannot remove agents",
        AgentRemoveRefusal::ScreenUnreachable,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct StaticSink(HubAgentRemoveResult, Mutex<Vec<AgentRemoveRequest>>);

    impl StaticSink {
        fn new(result: HubAgentRemoveResult) -> Self {
            Self(result, Mutex::default())
        }
    }

    impl Deliver<AgentRemoveRequest, HubAgentRemoveResult> for StaticSink {
        fn deliver(
            &self,
            request: AgentRemoveRequest,
            _: &PhonePermission,
        ) -> HubAgentRemoveResult {
            self.1.lock().unwrap().push(request);
            self.0.clone()
        }
    }

    struct BackendStub {
        known: &'static str,
        result: HubAgentRemoveResult,
        calls: Mutex<Vec<(String, String)>>,
    }

    impl AgentRemovals for BackendStub {
        fn remove(
            &self,
            agent_id: &str,
            action_id: &str,
            _: Duration,
            permission: &PhonePermission,
        ) -> Option<HubAgentRemoveResult> {
            if permission.to_write().is_err() {
                return Some(HubAgentRemoveResult::refused(
                    "Phone permission ended",
                    AgentRemoveRefusal::RemoveFailed,
                ));
            }
            if agent_id != self.known {
                return None;
            }
            self.calls
                .lock()
                .unwrap()
                .push((agent_id.to_owned(), action_id.to_owned()));
            Some(self.result.clone())
        }
    }

    #[test]
    fn screen_removal_wins_when_the_desktop_owns_the_agent() {
        let screen = StaticSink::new(HubAgentRemoveResult::removed());
        let backend = BackendStub {
            known: "agent-1",
            result: HubAgentRemoveResult::removed(),
            calls: Mutex::default(),
        };
        let result = answer(
            Some(&backend),
            Some(&screen),
            "agent-1".into(),
            "act-1".into(),
            &PhonePermission::always(),
        );
        assert!(result.removed);
        assert_eq!(screen.1.lock().unwrap().len(), 1);
        assert!(backend.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn falls_back_to_backend_when_screen_is_unreachable_or_does_not_know_agent() {
        for refusal in [
            AgentRemoveRefusal::ScreenUnreachable,
            AgentRemoveRefusal::AgentUnknown,
        ] {
            let screen = StaticSink::new(HubAgentRemoveResult::refused("not here", refusal));
            let backend = BackendStub {
                known: "agent-headless",
                result: HubAgentRemoveResult::removed(),
                calls: Mutex::default(),
            };
            let result = answer(
                Some(&backend),
                Some(&screen),
                "agent-headless".into(),
                "act-2".into(),
                &PhonePermission::always(),
            );
            assert!(result.removed, "refusal={refusal:?}");
            assert_eq!(backend.calls.lock().unwrap().len(), 1);
        }
    }

    #[test]
    fn empty_agent_or_action_is_refused_before_touching_screen_or_backend() {
        let screen = StaticSink::new(HubAgentRemoveResult::removed());
        let result = answer(
            None,
            Some(&screen),
            " ".into(),
            "act-1".into(),
            &PhonePermission::always(),
        );
        assert!(!result.removed);
        assert_eq!(result.code, Some(AgentRemoveRefusal::InvalidRequest));
        assert!(screen.1.lock().unwrap().is_empty());
    }
}
