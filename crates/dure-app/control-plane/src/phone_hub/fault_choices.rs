//! A phone's choice for this backend's agents that wait to go on after a
//! passing fault (#4529): what the desktop's two buttons do
//! (`agent_recovery.fault.settle`), on the same path. The phone names the
//! attempt, and this backend finds whose it is among those that wait.

use super::chats::BackendChats;
use crate::agent_recovery::passing_fault;
use crate::provider_recovery_api::FAULT_SETTLE_OPERATION;
use dure_app::{AgentRecoveryStore as _, AgentRecoveryWaitV1};
use dure_app_sqlite::SqliteDomainStore;
use dure_hub_protocol::fault_choice::FaultChoiceOutcome;
use dure_phone_hub::fault_choice::FaultChoices;
use dure_phone_hub::permission::PhonePermission;
use std::collections::HashMap;
use std::time::Duration;

impl FaultChoices for BackendChats {
    fn waiting(&self, within: Duration) -> HashMap<String, String> {
        let waits = self
            .backend()
            .ok()
            .and_then(|backend| self.wait(within, waiting(&backend.store)).flatten());
        waits
            .into_iter()
            .flatten()
            .map(|wait| (wait.agent_id.as_str().to_owned(), wait.attempt_id))
            .collect()
    }

    fn settle(
        &self,
        attempt_id: &str,
        go_on: bool,
        within: Duration,
        permission: &PhonePermission,
    ) -> FaultChoiceOutcome {
        // Refused by a backend that is being replaced, as from the desktop.
        let Ok((backend, _permit)) = self.admit(FAULT_SETTLE_OPERATION) else {
            return FaultChoiceOutcome::Unavailable;
        };
        let settled = async {
            let waits = waiting(&backend.store).await?;
            let Some(wait) = waits.into_iter().find(|wait| wait.attempt_id == attempt_id) else {
                return Some(false);
            };
            let now_ms = crate::provider_timeline_journal::now_ms().ok()?;
            permission.to_write().ok()?;
            passing_fault::settle(&backend, &wait.agent_id, attempt_id, go_on, now_ms)
                .await
                .ok()
        };
        match self.wait(within, settled).flatten() {
            Some(true) => FaultChoiceOutcome::Settled,
            Some(false) => FaultChoiceOutcome::Over,
            None => FaultChoiceOutcome::Unavailable,
        }
    }
}

/// `state`'s side of a phone's choice, as its hub holds it.
#[cfg(test)]
pub(crate) fn of(state: &std::sync::Arc<crate::ServiceState>) -> impl FaultChoices + use<> {
    BackendChats::new(std::sync::Arc::downgrade(state))
}

/// The waits after passing faults now. `None` when the store failed.
async fn waiting(store: &SqliteDomainStore) -> Option<Vec<AgentRecoveryWaitV1>> {
    let mut waits = store.agent_recovery_waits().await.ok()?;
    waits.retain(|wait| wait.repairs_passing_fault);
    Some(waits)
}
