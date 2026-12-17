//! A phone read one of this box's agents' results (#2056): its read mark
//! rises on this box's backend, which the desktop reads too.
//!
//! # Why the hub applies it, not the screen
//!
//! The mark is the backend's record (`agent_read.mark`), not a field of the
//! desktop client's Agent record. The host whose backend keeps it raises it
//! itself ([`AgentReads`]), with or without a screen, and it lists the rows
//! it does that for (`mark_read`).
//!
//! # What is decided here
//!
//! Only that the request names an agent and a turn count. Whether the
//! backend knows the agent is its own to say.

use dure_hub_protocol::agent_read::{AgentReadRefusal, HubAgentReadResult};
use dure_hub_protocol::catalog::HubCatalog;
use std::time::Duration;

/// How long a mark waits for the backend's store.
pub const MARK_BUDGET: Duration = Duration::from_secs(5);

/// The side that keeps this box's agents' read marks: its backend.
pub trait AgentReads: Send + Sync {
    /// Raises `agent_id`'s mark in the turn count `terminal_epoch` to
    /// `read_through`, within `within`.
    fn mark(
        &self,
        agent_id: &str,
        terminal_epoch: &str,
        read_through: u64,
        within: Duration,
    ) -> HubAgentReadResult;
}

/// Offers a mark, where this host raises marks (`raises`), on each row its
/// own backend keeps the agent of: a session of the box `local` says is this
/// host's, or a chat agent the list names as its own backend's (a chat agent
/// another backend runs is listed on this box too, while a screen is
/// attached). Every other row is offered none.
pub fn offer(catalog: &mut HubCatalog, raises: bool, local: impl Fn(&str) -> bool) {
    for session in &mut catalog.sessions {
        session.mark_read = raises && local(&session.box_id);
    }
    for chat in &mut catalog.chat_sessions {
        chat.mark_read = raises && chat.mark_read && local(&chat.box_id);
    }
}

/// Raise the mark, once the request names an agent and a count. A host that
/// keeps no marks lists no row for it, so a request that still reaches it is
/// refused as unavailable.
pub fn answer(
    reads: Option<&dyn AgentReads>,
    agent_id: &str,
    terminal_epoch: &str,
    read_through: u64,
) -> HubAgentReadResult {
    if agent_id.trim().is_empty() || terminal_epoch.trim().is_empty() {
        return HubAgentReadResult::refused(
            "The request names no agent or turn count",
            AgentReadRefusal::InvalidRequest,
        );
    }
    match reads {
        Some(reads) => reads.mark(agent_id, terminal_epoch, read_through, MARK_BUDGET),
        None => HubAgentReadResult::refused(
            "This computer keeps no read marks",
            AgentReadRefusal::Unavailable,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorded(Mutex<Vec<(String, String, u64)>>);

    impl AgentReads for Recorded {
        fn mark(
            &self,
            agent_id: &str,
            terminal_epoch: &str,
            read_through: u64,
            _: Duration,
        ) -> HubAgentReadResult {
            self.0
                .lock()
                .unwrap()
                .push((agent_id.into(), terminal_epoch.into(), read_through));
            HubAgentReadResult::applied(read_through)
        }
    }

    #[test]
    fn a_mark_is_offered_only_on_the_rows_this_hosts_backend_keeps() {
        let row = |box_id: &str| {
            crate::catalog::entry_from(&crate::test_hub::descriptor(), box_id, "Box", None)
        };
        let mut catalog = HubCatalog {
            boxes: Vec::new(),
            chat_sessions: Vec::new(),
            hub_catalog_version: dure_hub_protocol::catalog::HUB_CATALOG_VERSION,
            layout: None,
            push_registration: None,
            sessions: vec![row("this-laptop"), row("gate")],
            unreachable: Vec::new(),
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
        };
        assert!(catalog.sessions.iter().all(|row| !row.mark_read));
        offer(&mut catalog, true, |box_id| box_id == "this-laptop");
        let offered: Vec<_> = catalog.sessions.iter().map(|row| row.mark_read).collect();
        assert_eq!(offered, [true, false]);
        // A chat agent another backend runs is listed on this box too, as not
        // this backend's own (`LayoutState::chat_sessions`).
        let chat = |agent_id: &str, own: bool| dure_hub_protocol::agent_chat::HubChatSession {
            runs_on: None,
            agent_id: agent_id.into(),
            provider_id: "claude".into(),
            display_title: None,
            presentation: None,
            box_id: "this-laptop".into(),
            box_label: "Box".into(),
            watch: true,
            mark_read: own,
        };
        catalog.chat_sessions = vec![chat("own", true), chat("elsewhere", false)];
        offer(&mut catalog, true, |box_id| box_id == "this-laptop");
        let chats: Vec<_> = catalog
            .chat_sessions
            .iter()
            .map(|chat| chat.mark_read)
            .collect();
        assert_eq!(chats, [true, false]);
        // A host that raises no marks offers none.
        offer(&mut catalog, false, |_| true);
        assert!(catalog.sessions.iter().all(|row| !row.mark_read));
        assert!(catalog.chat_sessions.iter().all(|chat| !chat.mark_read));
    }

    #[test]
    fn a_mark_reaches_the_backend_only_when_it_names_an_agent_and_a_count() {
        let reads = Recorded::default();
        assert_eq!(
            answer(Some(&reads), "agent-1", "terminal-1", 3),
            HubAgentReadResult::applied(3)
        );
        for (agent_id, terminal_epoch) in [("", "terminal-1"), ("agent-1", " ")] {
            assert_eq!(
                answer(Some(&reads), agent_id, terminal_epoch, 3).code,
                Some(AgentReadRefusal::InvalidRequest)
            );
        }
        assert_eq!(
            *reads.0.lock().unwrap(),
            [("agent-1".to_owned(), "terminal-1".to_owned(), 3)]
        );
        assert_eq!(
            answer(None, "agent-1", "terminal-1", 3).code,
            Some(AgentReadRefusal::Unavailable)
        );
    }
}
