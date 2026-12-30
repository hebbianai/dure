//! The mutes of this backend's agents, for its phone hub (#2247): a phone sets
//! one on the path `agent_mute.set` takes (`crate::agent_mute`), so every
//! computer hears of it from the same announcement, also with the app closed.

use super::chats::BackendChats;
use crate::agent_mute::SetRefusal;
use dure_app::{AgentIdV1, AgentMuteV1, AgentMuteWriteV1};
use dure_hub_protocol::agent_setting::{AgentSettingRefusal, HubAgentSettingResult};
use dure_phone_hub::agent_mute::AgentMutes;
use dure_phone_hub::permission::{ENDED, PhonePermission};
use std::time::Duration;

impl AgentMutes for BackendChats {
    fn held(&self, agent_id: &str) -> Option<bool> {
        self.backend().ok()?.agent_mutes.held(agent_id)
    }

    fn set(
        &self,
        agent_id: &str,
        muted: bool,
        within: Duration,
        permission: &PhonePermission,
    ) -> Option<HubAgentSettingResult> {
        let agent_id = AgentIdV1::new(agent_id).ok()?;
        let backend = self.backend().ok()?;
        let mute = AgentMuteV1 { agent_id, muted };
        if permission.to_write().is_err() {
            return Some(HubAgentSettingResult::refused(
                ENDED,
                AgentSettingRefusal::ApplyFailed,
            ));
        }
        answer(self.wait(within, backend.agent_mutes.set(mute, false)))
    }
}

/// What the phone hears, or `None` where another backend runs the agent. One
/// this backend runs is never asked of the screen: it would be set twice.
fn answer(set: Option<Result<AgentMuteWriteV1, SetRefusal>>) -> Option<HubAgentSettingResult> {
    match set {
        Some(Ok(_)) => Some(HubAgentSettingResult::applied()),
        Some(Err(SetRefusal::AgentNotFound)) => None,
        Some(Err(SetRefusal::Unavailable)) | None => Some(HubAgentSettingResult::refused(
            "This computer could not record it now",
            AgentSettingRefusal::ScreenSilent,
        )),
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_agent_of_another_backend_is_left_to_the_screen() {
        assert_eq!(answer(Some(Err(SetRefusal::AgentNotFound))), None);
        for silent in [None, Some(Err(SetRefusal::Unavailable))] {
            let told = answer(silent).expect("it answers itself");
            assert!(!told.applied);
        }
    }
}
