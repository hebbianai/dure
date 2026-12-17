//! A phone read one of this box's agents' results (#2056): its read mark
//! rises on this box's backend, which the desktop reads too.
//!
//! # Why the hub applies it, not the screen
//!
//! The mark is the backend's record (`agent_read.mark`), not a field of the
//! desktop client's Agent record. The host whose backend keeps it raises it
//! itself ([`AgentReads`]), so a phone's read counts with the app closed, and
//! it lists the rows it does that for (`mark_read`).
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

/// Offers a mark on each row of `catalog` whose box `local` says is this
/// host's own: its backend keeps those agents' marks.
pub fn offer(catalog: &mut HubCatalog, local: impl Fn(&str) -> bool) {
    for session in &mut catalog.sessions {
        session.mark_read = local(&session.box_id);
    }
    for chat in &mut catalog.chat_sessions {
        chat.mark_read = local(&chat.box_id);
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
    fn a_mark_is_offered_on_this_boxs_rows_only() {
        let row = |box_id: &str| {
            crate::catalog::entry_from(&crate::test_hub::descriptor(), box_id, "Box", None)
        };
        let mut catalog = HubCatalog {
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
        offer(&mut catalog, |box_id| box_id == "this-laptop");
        let offered: Vec<_> = catalog.sessions.iter().map(|row| row.mark_read).collect();
        assert_eq!(offered, [true, false]);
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
