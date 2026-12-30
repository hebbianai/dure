//! Whether this backend's agents follow their pull requests, for its phone hub
//! (#3272): a phone reads and sets it through the same rules
//! `agent_runtime.follow_checks.*` applies (`crate::pull_requests::follow`),
//! with or without the desktop app open.

use super::chats::BackendChats;
use crate::BackendDispatchError;
use crate::pull_requests::follow;
use dure_app::AgentIdV1;
use dure_hub_protocol::agent_setting::{AgentSettingRefusal, HubAgentSettingResult};
use dure_phone_hub::agent_follow_pr::{PullRequestFollows, PullRequestStatus};
use dure_phone_hub::permission::{Asks, ENDED, PhonePermission};
use serde_json::Value;
use std::collections::HashMap;
use std::time::Duration;

impl PullRequestFollows for BackendChats {
    fn statuses(&self, agent_ids: &[&str], within: Duration) -> HashMap<String, PullRequestStatus> {
        let Ok(backend) = self.backend() else {
            return HashMap::new();
        };
        self.wait(within, follow::statuses(&backend, agent_ids))
            .and_then(Result::ok)
            .unwrap_or_default()
    }

    fn set(
        &self,
        agent_id: &str,
        following: bool,
        within: Duration,
        permission: &PhonePermission,
    ) -> HubAgentSettingResult {
        let Ok(agent_id) = AgentIdV1::new(agent_id) else {
            return answer(Err("agent_follow_checks_agent_not_found"));
        };
        let allowed = permission.clone();
        let written = self.run_full(
            follow::SET,
            within,
            Asks::Writes(permission),
            |backend| async move {
                if allowed.to_write().is_err() {
                    return Err(
                        BackendDispatchError::terminal("phone_not_paired").with_message(ENDED)
                    );
                }
                follow::set_follow(&backend, &agent_id, following)
                    .await
                    .map(|()| Value::Null)
                    .map_err(BackendDispatchError::from)
            },
        );
        answer(written.as_ref().map(|_| ()).map_err(|e| e.code.as_str()))
    }
}

fn answer(set: Result<(), &str>) -> HubAgentSettingResult {
    match set {
        Ok(()) => HubAgentSettingResult::applied(),
        Err("agent_follow_checks_agent_not_found") => HubAgentSettingResult::refused(
            "This computer has no such agent",
            AgentSettingRefusal::AgentUnknown,
        ),
        Err("agent_follow_checks_no_branch") => HubAgentSettingResult::refused(
            "This agent has no branch to follow.",
            AgentSettingRefusal::NoBranch,
        ),
        Err("phone_not_paired") => {
            HubAgentSettingResult::refused(ENDED, AgentSettingRefusal::ApplyFailed)
        }
        Err("backend_request_deadline_exceeded") => HubAgentSettingResult::refused(
            "This computer could not record it now",
            AgentSettingRefusal::ScreenSilent,
        ),
        Err(_) => HubAgentSettingResult::refused(
            "This computer could not record it now",
            AgentSettingRefusal::ApplyFailed,
        ),
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_backend_outcome_maps_to_its_setting_answer() {
        assert_eq!(answer(Ok(())), HubAgentSettingResult::applied());
        assert_eq!(
            answer(Err("agent_follow_checks_agent_not_found")).code,
            Some(AgentSettingRefusal::AgentUnknown)
        );
        assert_eq!(
            answer(Err("agent_follow_checks_no_branch")).code,
            Some(AgentSettingRefusal::NoBranch)
        );
        assert_eq!(
            answer(Err("backend_request_deadline_exceeded")).code,
            Some(AgentSettingRefusal::ScreenSilent)
        );
        for other in ["phone_not_paired", "agent_runtime_store_failed"] {
            assert_eq!(
                answer(Err(other)).code,
                Some(AgentSettingRefusal::ApplyFailed),
                "{other}"
            );
        }
    }
}
