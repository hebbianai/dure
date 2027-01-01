//! Removing one of this box's agents from a paired phone (#3587).
//!
//! # Who removes it
//!
//! This box's own backend ([`AgentRemovals`]), with the operation the
//! desktop's Remove runs there (`agent_runtime.remove`). It decides whether
//! the agent can be removed, both for the list ([`present`]) and again when
//! the request comes, and its record names the phone that asked. An agent
//! another backend runs is not offered: that computer's own hub offers it.
//!
//! # What the screen does
//!
//! Once the backend removed the agent, an attached desktop is told, so its
//! row and panes go as well. It runs its own Remove, which finds the removal
//! the backend recorded and only closes what it still shows. It is told
//! nothing before, and its answer never changes the phone's.
//!
//! The workspace, the worktree and the conversation history stay.

use super::roundtrip::{Deliver, ROUND_TRIP_DEADLINE, RoundTrip};
use crate::permission::PhonePermission;
use dure_hub_protocol::agent_remove::{AgentRemoveRefusal, HubAgentRemoveResult};
use dure_hub_protocol::catalog::HubCatalog;
use serde::Serialize;
use std::collections::HashSet;
use std::time::Duration;

/// How long the backend has to stop and remove the agent, so that it and the
/// screen after it both answer before the phone stops waiting. A removal that
/// takes longer goes on; the phone asks again with the same `action_id`.
pub const REMOVE_BUDGET: Duration =
    ROUND_TRIP_DEADLINE.saturating_sub(<HubAgentRemoveResult as RoundTrip>::DEADLINE);

/// How long a list waits to learn which of its agents can be removed.
pub const REMOVABLE_BUDGET: Duration = Duration::from_secs(2);

/// What the screen is told.
#[derive(Clone, Debug, Serialize)]
pub struct AgentRemoveRequest {
    /// The catalog row's `presentation.agent_id`.
    pub agent_id: String,
}

/// The desktop screen, which closes the row and panes of a removed agent.
pub type AgentRemoveSink = dyn Deliver<AgentRemoveRequest, HubAgentRemoveResult>;

/// Round trips still waiting for the screen.
pub type PendingAgentRemove = super::roundtrip::PendingRoundTrips<HubAgentRemoveResult>;

/// One press of Remove, and the paired phone it came from.
#[derive(Clone, Copy, Debug)]
pub struct AgentRemoval<'a> {
    pub agent_id: &'a str,
    /// The phone's name for the press. A retry of it repeats the name.
    pub action_id: &'a str,
    pub device_id: &'a str,
    pub device_label: &'a str,
}

/// The side that removes this box's own agents: its backend.
pub trait AgentRemovals: Send + Sync {
    /// Those of `agent_ids` it can remove now, within `within`. None when it
    /// did not answer in time.
    fn removable(&self, agent_ids: &[&str], within: Duration) -> HashSet<String>;

    /// Stops and removes the agent, after checking again that it can. The same
    /// press of the same phone removes once and gets the same answer.
    fn remove(
        &self,
        removal: AgentRemoval<'_>,
        within: Duration,
        permission: &PhonePermission,
    ) -> HubAgentRemoveResult;
}

impl super::roundtrip::RoundTrip for HubAgentRemoveResult {
    const PREFIX: &'static str = "agent-remove";
    const EVENT: &'static str = "hub://agent-remove";

    // The agent is already removed when the screen is asked, so the phone's
    // answer does not wait long for the row to close.
    const DEADLINE: Duration = Duration::from_secs(5);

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

/// Says on each row whether a phone may ask to remove its agent. Only this
/// box's backend says so, so what a row said before is dropped. `local` says
/// which boxes are this host's.
pub fn present(
    catalog: &mut HubCatalog,
    removals: Option<&dyn AgentRemovals>,
    local: impl Fn(&str) -> bool,
) {
    let mut rows = Vec::new();
    for session in &mut catalog.sessions {
        if let Some(presentation) = session.presentation.as_mut() {
            presentation.removable = false;
            if local(&session.box_id)
                && let Some(agent_id) = presentation.agent_id.clone()
            {
                rows.push((agent_id, presentation));
            }
        }
    }
    for chat in &mut catalog.chat_sessions {
        if let Some(presentation) = chat.presentation.as_mut() {
            presentation.removable = false;
        }
        // `mark_read` names the chat agents this box's own backend runs.
        if chat.mark_read && local(&chat.box_id) {
            let presentation = chat.presentation.get_or_insert_default();
            rows.push((chat.agent_id.clone(), presentation));
        }
    }
    let Some(removals) = removals.filter(|_| !rows.is_empty()) else {
        return;
    };
    let asked: Vec<&str> = rows.iter().map(|(agent_id, _)| agent_id.as_str()).collect();
    let removable = removals.removable(&asked, REMOVABLE_BUDGET);
    for (agent_id, presentation) in rows {
        if removable.contains(&agent_id) {
            presentation.agent_id.get_or_insert(agent_id);
            presentation.removable = true;
        }
    }
}

/// Remove the agent, then tell the screen.
pub fn answer(
    removals: Option<&dyn AgentRemovals>,
    sink: Option<&AgentRemoveSink>,
    removal: AgentRemoval<'_>,
    permission: &PhonePermission,
) -> HubAgentRemoveResult {
    if removal.agent_id.trim().is_empty() || removal.action_id.trim().is_empty() {
        return HubAgentRemoveResult::refused(
            "The request names no agent or press",
            AgentRemoveRefusal::InvalidRequest,
        );
    }
    let Some(removals) = removals else {
        return HubAgentRemoveResult::refused(
            "This computer removes no agent for a phone",
            AgentRemoveRefusal::NotRemovable,
        );
    };
    let result = removals.remove(removal, REMOVE_BUDGET, permission);
    if result.removed
        && let Some(sink) = sink
    {
        let request = AgentRemoveRequest {
            agent_id: removal.agent_id.to_owned(),
        };
        // The agent is gone either way. A screen that is closed, older or
        // silent keeps an ended row until the person removes it there.
        let _ = sink.deliver(request, permission);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::catalog::SessionPresentation;
    use std::sync::Mutex;

    /// A backend that removes `own` once and remembers who asked, and a screen.
    #[derive(Default)]
    struct Side {
        calls: Mutex<Vec<String>>,
        silent_screen: bool,
    }

    impl AgentRemovals for Side {
        fn removable(&self, agent_ids: &[&str], _: Duration) -> HashSet<String> {
            let own = agent_ids.iter().filter(|id| id.starts_with("own"));
            own.map(|id| (*id).to_owned()).collect()
        }

        fn remove(
            &self,
            removal: AgentRemoval<'_>,
            _: Duration,
            _: &PhonePermission,
        ) -> HubAgentRemoveResult {
            self.calls.lock().unwrap().push(format!(
                "backend {} {} {}",
                removal.agent_id, removal.action_id, removal.device_label
            ));
            if removal.agent_id.starts_with("own") {
                HubAgentRemoveResult::removed()
            } else {
                HubAgentRemoveResult::refused("no", AgentRemoveRefusal::NotRemovable)
            }
        }
    }

    impl Deliver<AgentRemoveRequest, HubAgentRemoveResult> for Side {
        fn deliver(
            &self,
            request: AgentRemoveRequest,
            _: &PhonePermission,
        ) -> HubAgentRemoveResult {
            let mut calls = self.calls.lock().unwrap();
            calls.push(format!("screen {}", request.agent_id));
            if self.silent_screen {
                HubAgentRemoveResult::timed_out()
            } else {
                HubAgentRemoveResult::removed()
            }
        }
    }

    fn press<'a>(agent_id: &'a str, action_id: &'a str) -> AgentRemoval<'a> {
        AgentRemoval {
            agent_id,
            action_id,
            device_id: "device-1",
            device_label: "Test phone",
        }
    }

    fn ask(side: &Side, removal: AgentRemoval<'_>) -> (HubAgentRemoveResult, Vec<String>) {
        let result = answer(Some(side), Some(side), removal, &PhonePermission::always());
        (result, std::mem::take(&mut *side.calls.lock().unwrap()))
    }

    #[test]
    fn the_backend_removes_it_before_the_screen_is_told() {
        let (result, calls) = ask(&Side::default(), press("own", "press-1"));
        assert!(result.removed);
        assert_eq!(calls, ["backend own press-1 Test phone", "screen own"]);
    }

    #[test]
    fn a_screen_that_does_not_answer_leaves_the_agent_removed() {
        let side = Side {
            silent_screen: true,
            ..Side::default()
        };
        assert_eq!(
            ask(&side, press("own", "press-1")).0,
            HubAgentRemoveResult::removed()
        );
    }

    #[test]
    fn what_the_backend_refuses_never_reaches_the_screen() {
        let (result, calls) = ask(&Side::default(), press("other", "press-1"));
        assert_eq!(result.code, Some(AgentRemoveRefusal::NotRemovable));
        assert_eq!(calls, ["backend other press-1 Test phone"]);
    }

    #[test]
    fn a_request_that_names_no_agent_or_press_reaches_nobody() {
        for removal in [press(" ", "press-1"), press("own", "")] {
            let (result, calls) = ask(&Side::default(), removal);
            assert_eq!(result.code, Some(AgentRemoveRefusal::InvalidRequest));
            assert_eq!(calls, Vec::<String>::new());
        }
    }

    #[test]
    fn a_hub_without_a_backend_removes_nothing() {
        let side = Side::default();
        let removal = press("own", "press-1");
        let result = answer(None, Some(&side), removal, &PhonePermission::always());
        assert_eq!(result.code, Some(AgentRemoveRefusal::NotRemovable));
        assert!(side.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn both_waits_end_before_the_phone_stops_waiting() {
        let screen = <HubAgentRemoveResult as RoundTrip>::DEADLINE;
        assert!(REMOVE_BUDGET + screen <= ROUND_TRIP_DEADLINE);
        assert!(!REMOVE_BUDGET.is_zero());
    }

    /// Only the backend's word counts: not the screen's, nor for another box.
    #[test]
    fn a_row_is_removable_only_where_this_backend_says_so() {
        let row = |box_id: &str, agent_id: &str, removable: bool| {
            let descriptor = crate::test_hub::descriptor();
            let mut row = crate::catalog::entry_from(&descriptor, box_id, "Box", None);
            row.presentation = Some(SessionPresentation {
                agent_id: Some(agent_id.into()),
                removable,
                ..Default::default()
            });
            row
        };
        let sessions = || {
            vec![
                row("here", "own", false),
                row("here", "other", true),
                row("elsewhere", "own-there", true),
            ]
        };
        let said = |removals: Option<&dyn AgentRemovals>| {
            let mut catalog = HubCatalog {
                boxes: Vec::new(),
                held_hosts: false,
                needs_server_key: false,
                direct_hosts: None,
                chat_sessions: Vec::new(),
                changes: None,
                hub_catalog_version: dure_hub_protocol::catalog::HUB_CATALOG_VERSION,
                now_unix_ms: None,
                layout: None,
                push_registration: None,
                sessions: sessions(),
                unreachable: Vec::new(),
                ssh_key_asks: Vec::new(),
                ssh_key_answer: false,
                folder_questions: Vec::new(),
                server_folder_questions: Vec::new(),
                folder_answer: false,
                personal: None,
                agent_spawn: None,
            };
            present(&mut catalog, removals, |box_id| box_id == "here");
            let rows = catalog.sessions.into_iter();
            rows.map(|row| row.presentation.unwrap().removable)
                .collect::<Vec<_>>()
        };
        assert_eq!(said(Some(&Side::default())), [true, false, false]);
        assert_eq!(said(None), [false, false, false]);
    }
}
