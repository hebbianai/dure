//! Removing this backend's own agents for a paired phone (#3587).
//!
//! A failed start uses `agent_spawn.discard`. For agents that ran, use
//! the same operation the desktop's Remove runs here, `agent_runtime.remove`:
//! the same admission, journal and recovery, which keep the workspace, the
//! worktree and the history. Only the record differs: it names the phone.

use super::chats::BackendChats;
use crate::agent_runtime_close_apply::AgentRuntimeStopBodyV1;
use crate::agent_runtime_remove_apply::{NOT_REMOVABLE, UNKNOWN_AGENT, apply_from};
use crate::agent_runtime_stop_boundary::SOURCE_RETAINED_CODE;
use crate::{BackendDispatchError, agent_spawn_discard};
use dure_app::AgentSpawnJournalStore as _;
use dure_app::{AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1, AgentIdV1, AgentRuntimeRemovalRequesterV1};
use dure_hub_protocol::agent_remove::{AgentRemoveRefusal, HubAgentRemoveResult, RemovePress};
use dure_phone_hub::agent_remove::{AgentRemoval, AgentRemovals};
use dure_phone_hub::permission::{Asks, PhonePermission};
use serde_json::Value;
use std::collections::HashSet;
use std::time::Duration;

const OPERATION: &str = "agent_runtime.remove";

impl AgentRemovals for BackendChats {
    fn removable(&self, agent_ids: &[&str], within: Duration) -> HashSet<String> {
        let Ok(backend) = self.backend() else {
            return HashSet::new();
        };
        self.wait(within, backend.store.removable_agents(agent_ids))
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .collect()
    }

    fn remove(
        &self,
        removal: AgentRemoval<'_>,
        within: Duration,
        permission: &PhonePermission,
    ) -> HubAgentRemoveResult {
        let Ok(agent_id) = AgentIdV1::new(removal.agent_id) else {
            return answer(Err(UNKNOWN_AGENT));
        };
        // A failed-start press stays a discard even if a desktop retry has
        // since succeeded. Never fall through to stopping that new runtime.
        let press = RemovePress::read(removal.action_id);
        if press == RemovePress::Unreadable {
            return answer(Err(NOT_REMOVABLE));
        }
        if let RemovePress::FailedStart { at_ms: at } = press {
            let allowed = permission.clone();
            let removed = self.run_full(
                agent_spawn_discard::OPERATION,
                within,
                Asks::Writes(permission),
                |state| async move {
                    let _guard = state.agent_operations.acquire(&agent_id).await;
                    let run = state
                        .store
                        .agent_spawn_receipt_by_agent_id(&agent_id)
                        .await
                        .map_err(|_| agent_spawn_discard::unreadable())?
                        .ok_or_else(|| BackendDispatchError::terminal(UNKNOWN_AGENT))?;
                    let discarded =
                        run.terminal_code.as_deref() == Some(agent_spawn_discard::DISCARDED);
                    if !allowed.holds()
                        || run.plan.authority.backend_id != state.descriptor.backend_id
                    {
                        return Err(BackendDispatchError::terminal(NOT_REMOVABLE));
                    }
                    let launched = run.completed.iter().any(|step| {
                        matches!(
                            step.stage,
                            dure_app::AgentSpawnStageV1::RuntimeLaunch
                                | dure_app::AgentSpawnStageV1::StructuredLaunch
                        )
                    });
                    if launched {
                        return Err(BackendDispatchError::terminal(SOURCE_RETAINED_CODE));
                    }
                    let stage = match &run.recovery {
                        dure_app::AgentSpawnRecoveryDirectiveV1::RetryRequired {
                            stage, ..
                        } => Some(*stage),
                        _ => None,
                    };
                    // Only the terminal code can identify an ended folder decision.
                    let code = if run.state == dure_app::AgentSpawnJournalStateV1::Failed {
                        run.terminal_code.as_deref()
                    } else {
                        run.failure_code()
                    };
                    if !discarded
                        && (run.updated_at_ms != at
                            || super::personal_direct::failed_start(
                                run.state.clone(),
                                stage,
                                code,
                                launched,
                                at,
                                crate::now_ms().unwrap_or_default(),
                            )
                            .is_none())
                    {
                        return Err(BackendDispatchError::terminal(NOT_REMOVABLE));
                    }
                    agent_spawn_discard::discard_locked(&state, run, agent_spawn_discard::DISCARDED)
                        .await
                },
            );
            return answer(
                removed
                    .as_ref()
                    .map(drop)
                    .map_err(|error| error.code.as_str()),
            );
        }
        let requested_by = AgentRuntimeRemovalRequesterV1 {
            device_id: removal.device_id.to_owned(),
            device_label: removal.device_label.to_owned(),
            action_id: removal.action_id.to_owned(),
        };
        let attempt = attempt_id(&agent_id, &requested_by);
        let body = AgentRuntimeStopBodyV1 {
            schema_version: AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
            agent_id,
        };
        let removed: Result<Value, _> = self.run_full(
            OPERATION,
            within,
            Asks::Writes(permission),
            |backend| async move {
                apply_from(&backend, &attempt, body, Some(&requested_by)).await
            },
        );
        answer(
            removed
                .as_ref()
                .map(drop)
                .map_err(|error| error.code.as_str()),
        )
    }
}

/// One name for each press of each phone. JSON keeps the parts apart whatever
/// a phone puts in them.
fn attempt_id(agent_id: &AgentIdV1, requested_by: &AgentRuntimeRemovalRequesterV1) -> String {
    serde_json::json!([
        "phone-remove",
        requested_by.device_id,
        agent_id.as_str(),
        requested_by.action_id
    ])
    .to_string()
}

fn answer(removed: Result<(), &str>) -> HubAgentRemoveResult {
    let (detail, code) = match removed {
        Ok(()) => return HubAgentRemoveResult::removed(),
        Err(UNKNOWN_AGENT) => (
            "This computer has no such agent",
            AgentRemoveRefusal::AgentUnknown,
        ),
        Err(NOT_REMOVABLE) => (
            "The agent is already removed or being removed",
            AgentRemoveRefusal::NotRemovable,
        ),
        Err(SOURCE_RETAINED_CODE) => (
            "The agent's process did not stop",
            AgentRemoveRefusal::SourceRetained,
        ),
        // A launch left a session that the start did not record. Asking again
        // meets it again.
        Err(agent_spawn_discard::HAS_RUNTIME) => (
            "The agent may be running",
            AgentRemoveRefusal::SourceRetained,
        ),
        Err("backend_request_deadline_exceeded") => (
            "The agent is still being removed",
            AgentRemoveRefusal::ScreenSilent,
        ),
        Err(_) => (
            "This computer could not remove the agent",
            AgentRemoveRefusal::RemoveFailed,
        ),
    };
    HubAgentRemoveResult::refused(detail, code)
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_failure_has_its_own_reason() {
        let code = |failure| answer(Err(failure)).code.unwrap();
        assert_eq!(code(UNKNOWN_AGENT), AgentRemoveRefusal::AgentUnknown);
        assert_eq!(code(NOT_REMOVABLE), AgentRemoveRefusal::NotRemovable);
        for kept in [SOURCE_RETAINED_CODE, agent_spawn_discard::HAS_RUNTIME] {
            assert_eq!(code(kept), AgentRemoveRefusal::SourceRetained);
        }
        assert_eq!(
            code("backend_request_deadline_exceeded"),
            AgentRemoveRefusal::ScreenSilent
        );
        assert_eq!(
            code("agent_runtime_stop_conflict"),
            AgentRemoveRefusal::RemoveFailed
        );
    }

    #[test]
    fn an_attempt_is_one_press_of_one_phone() {
        let agent = AgentIdV1::new("agent-1").unwrap();
        let named = |device: &str, action: &str| {
            attempt_id(
                &agent,
                &AgentRuntimeRemovalRequesterV1 {
                    device_id: device.into(),
                    device_label: "Phone".into(),
                    action_id: action.into(),
                },
            )
        };
        assert_eq!(named("a", "1"), named("a", "1"));
        assert_ne!(named("a", "1"), named("b", "1"));
        assert_ne!(named("a", "1"), named("a", "2"));
        assert_ne!(named("a:agent-1", "1"), named("a", "agent-1:1"));
    }
}
