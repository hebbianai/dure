//! Stopping and removing this backend's own Agents from a paired phone.
//!
//! Uses the same durable `agent_runtime_remove_apply` path as `dure remove`
//! and desktop removal, always preserving workspaces, worktrees and history.

use super::chats::BackendChats;
use crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1;
use crate::agent_runtime_remove_apply;
use dure_app::{AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1, AgentIdV1};
use dure_hub_protocol::agent_remove::{AgentRemoveRefusal, HubAgentRemoveResult};
use dure_phone_hub::agent_remove::AgentRemovals;
use dure_phone_hub::permission::{ENDED, PhonePermission};
use std::time::Duration;

impl AgentRemovals for BackendChats {
    fn remove(
        &self,
        agent_id: &str,
        action_id: &str,
        within: Duration,
        permission: &PhonePermission,
    ) -> Option<HubAgentRemoveResult> {
        let agent_id = AgentIdV1::new(agent_id).ok()?;
        let backend = self.backend().ok()?;
        if permission.to_write().is_err() {
            return Some(HubAgentRemoveResult::refused(
                ENDED,
                AgentRemoveRefusal::RemoveFailed,
            ));
        }
        let attempt_id = format!("phone-remove:{}:{action_id}", agent_id.as_str());
        let body = AgentRuntimeStopBodyV1 {
            schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
            agent_id,
        };
        let outcome = self.wait(within, async move {
            agent_runtime_remove_apply::apply(&backend, &attempt_id, body).await
        });
        answer(outcome)
    }
}

fn answer(
    outcome: Option<Result<serde_json::Value, crate::BackendDispatchError>>,
) -> Option<HubAgentRemoveResult> {
    match outcome {
        Some(Ok(_)) => Some(HubAgentRemoveResult::removed()),
        Some(Err(error)) if error.code == "agent_runtime_stop_not_found" => None,
        Some(Err(error)) if error.code == "agent_runtime_source_retained" => {
            Some(HubAgentRemoveResult::refused(
                "The backend retained the agent's runtime while stopping it",
                AgentRemoveRefusal::SourceRetained,
            ))
        }
        Some(Err(error)) => {
            let detail = if error.message.trim().is_empty() {
                "This computer could not remove the agent".to_string()
            } else {
                error.message
            };
            Some(HubAgentRemoveResult::refused(
                detail,
                AgentRemoveRefusal::RemoveFailed,
            ))
        }
        None => Some(HubAgentRemoveResult::refused(
            "This computer did not finish removing the agent in time",
            AgentRemoveRefusal::ScreenSilent,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_agent_returns_none_and_source_retained_maps_to_refusal() {
        assert_eq!(
            answer(Some(Err(crate::BackendDispatchError::terminal(
                "agent_runtime_stop_not_found"
            )))),
            None
        );
        let retained = answer(Some(Err(crate::BackendDispatchError::from(
            "agent_runtime_source_retained",
        ))))
        .expect("retained refusal");
        assert!(!retained.removed);
        assert_eq!(retained.code, Some(AgentRemoveRefusal::SourceRetained));
    }
}
