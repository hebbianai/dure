//! A phone's read of this backend's agents' results (#2056): the hub raises
//! the agent's read mark on the path `agent_read.mark` takes
//! ([`crate::agent_read::raise`]), so the desktop hears of it from the same
//! announcement, also with the app closed. The rows the hub serves with no
//! screen say how far they were read by the same marks.

use super::chats::BackendChats;
use crate::SqliteDomainStore;
use crate::agent_read::{MAX_AGENTS, RaiseRefusal, raise_for};
use dure_app::{AgentIdV1, AgentReadMarkV1};
use dure_hub_protocol::agent_read::{AgentReadRefusal, HubAgentReadResult};
use dure_phone_hub::agent_read::{AgentReads, Marks};
use dure_phone_hub::permission::PhonePermission;
use std::time::Duration;

impl AgentReads for BackendChats {
    fn mark(
        &self,
        agent_id: &str,
        terminal_epoch: &str,
        read_through: u64,
        within: Duration,
        permission: &PhonePermission,
    ) -> HubAgentReadResult {
        self.mark_for(
            "",
            agent_id,
            terminal_epoch,
            read_through,
            within,
            permission,
        )
    }

    fn mark_for(
        &self,
        device_id: &str,
        agent_id: &str,
        terminal_epoch: &str,
        read_through: u64,
        within: Duration,
        permission: &PhonePermission,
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
        if permission.to_write().is_err() {
            return unavailable();
        }
        let acting_phone = (!device_id.is_empty()).then_some(device_id);
        match self.wait(within, raise_for(&backend, &mark, acting_phone)) {
            Some(Ok(written)) => HubAgentReadResult::applied(written.mark.read_through),
            Some(Err(RaiseRefusal::Invalid)) => HubAgentReadResult::refused(
                "The request names no turn this computer keeps",
                AgentReadRefusal::InvalidRequest,
            ),
            Some(Err(RaiseRefusal::AgentNotFound)) => HubAgentReadResult::refused(
                "This computer has no such agent",
                AgentReadRefusal::AgentUnknown,
            ),
            Some(Err(RaiseRefusal::Unavailable)) | None => unavailable(),
        }
    }

    fn marks(&self, agent_ids: &[String], within: Duration) -> Option<Marks> {
        let read = self.backend().ok().and_then(|backend| {
            self.wait(within, marks_of(&backend.store, agent_ids))
                .flatten()
        });
        self.last_marks(read)
    }
}

/// The marks `store` keeps of `agent_ids`, by agent and turn count, read in
/// the batches `agent_read.marks` takes. `None` when the store failed. A
/// name that is no Agent id has none.
pub(super) async fn marks_of(store: &SqliteDomainStore, agent_ids: &[String]) -> Option<Marks> {
    let ids: Vec<AgentIdV1> = agent_ids
        .iter()
        .filter_map(|id| AgentIdV1::new(id.as_str()).ok())
        .collect();
    let mut marks = Marks::new();
    for batch in ids.chunks(MAX_AGENTS) {
        for mark in store.agent_read_marks(batch).await.ok()? {
            marks
                .entry(mark.agent_id.as_str().to_owned())
                .or_default()
                .insert(mark.terminal_epoch, mark.read_through);
        }
    }
    Some(marks)
}

fn unavailable() -> HubAgentReadResult {
    HubAgentReadResult::refused(
        "This computer could not record it now",
        AgentReadRefusal::Unavailable,
    )
}
