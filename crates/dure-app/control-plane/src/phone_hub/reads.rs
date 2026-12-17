//! A phone's read of this backend's agents' results (#2056): the hub raises
//! the agent's read mark on the path `agent_read.mark` takes
//! ([`crate::agent_read::raise`]), so the desktop hears of it from the same
//! announcement, also with the app closed.

use super::chats::BackendChats;
use crate::agent_read::{RaiseRefusal, raise};
use dure_app::{AgentIdV1, AgentReadMarkV1};
use dure_hub_protocol::agent_read::{AgentReadRefusal, HubAgentReadResult};
use dure_phone_hub::agent_read::AgentReads;
use std::time::Duration;

impl AgentReads for BackendChats {
    fn mark(
        &self,
        agent_id: &str,
        terminal_epoch: &str,
        read_through: u64,
        within: Duration,
    ) -> HubAgentReadResult {
        let Ok(agent_id) = AgentIdV1::new(agent_id) else {
            return HubAgentReadResult::refused(
                "The request names no agent of this computer",
                AgentReadRefusal::InvalidRequest,
            );
        };
        let Ok(backend) = self.backend() else {
            return unavailable();
        };
        let mark = AgentReadMarkV1 {
            agent_id,
            terminal_epoch: terminal_epoch.to_owned(),
            read_through,
        };
        match self.wait(within, raise(&backend, &mark)) {
            Some(Ok(written)) => HubAgentReadResult::applied(written.mark.read_through),
            Some(Err(RaiseRefusal::Invalid)) => HubAgentReadResult::refused(
                "The request names no turn this computer keeps",
                AgentReadRefusal::InvalidRequest,
            ),
            Some(Err(RaiseRefusal::AgentNotFound)) => HubAgentReadResult::refused(
                "This computer has no such agent",
                AgentReadRefusal::AgentUnknown,
            ),
            Some(Err(RaiseRefusal::Uncounted)) => HubAgentReadResult::refused(
                "This computer does not count the agent's turns",
                AgentReadRefusal::Uncounted,
            ),
            Some(Err(RaiseRefusal::Unavailable)) | None => unavailable(),
        }
    }
}

fn unavailable() -> HubAgentReadResult {
    HubAgentReadResult::refused(
        "This computer could not record it now",
        AgentReadRefusal::Unavailable,
    )
}
