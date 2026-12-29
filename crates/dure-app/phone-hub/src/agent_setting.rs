//! A phone asked to change one setting of the desktop's Agent, such as muting
//! its notifications.
//!
//! # Who answers
//!
//! The mute ([`super::agent_mute`]) of an agent this box's backend runs is
//! that backend's; mutes of an agent another backend runs fall through to the
//! desktop client. Pull request following ([`super::agent_follow_pr`]) is
//! always answered by this box's own backend and never forwarded to the screen
//! (each Host's own hub offers it for its own agents). Every other setting is
//! the desktop client's to change: this module delivers the request to the
//! screen and waits, like [`super::session_account`].
//!
//! # What is decided here
//!
//! Only that the request names an agent. Whether there is such an agent is
//! for the side that answers to say.

use super::agent_follow_pr::PullRequestFollows;
use super::agent_mute::{AgentMutes, SET_BUDGET};
use super::roundtrip::{Deliver, deliver_or};
use crate::permission::PhonePermission;
use dure_hub_protocol::agent_setting::{AgentSetting, AgentSettingRefusal, HubAgentSettingResult};
use serde::Serialize;
use std::time::Duration;

/// What the screen is asked.
#[derive(Clone, Debug, Serialize)]
pub struct AgentSettingRequest {
    /// The catalog row's `presentation.agent_id`.
    pub agent_id: String,
    pub setting: AgentSetting,
}

/// The side that owns the Agent record — the desktop screen.
pub type AgentSettingSink = dyn Deliver<AgentSettingRequest, HubAgentSettingResult>;

/// Round trips still waiting for the screen. The rules are [`super::roundtrip`]'s.
pub type PendingAgentSetting = super::roundtrip::PendingRoundTrips<HubAgentSettingResult>;

impl super::roundtrip::RoundTrip for HubAgentSettingResult {
    const PREFIX: &'static str = "agent-setting";
    const EVENT: &'static str = "hub://agent-setting";
    /// Setting a field on the Agent record takes the screen a frame, so a
    /// silent screen is told sooner than the work kinds'
    /// [`super::roundtrip::ROUND_TRIP_DEADLINE`].
    const DEADLINE: Duration = Duration::from_secs(8);

    fn undeliverable() -> Self {
        Self::refused(
            "Could not forward the request to the desktop client",
            AgentSettingRefusal::ScreenUnreachable,
        )
    }

    /// The setting carries its value, so asking again is safe: the phone
    /// may offer the same press once more.
    fn timed_out() -> Self {
        Self::refused(
            "The desktop client did not respond in time",
            AgentSettingRefusal::ScreenSilent,
        )
    }
}

/// The answer as it crosses the screen link, in the codec the phone reads.
impl super::screen_link::ScreenKind for HubAgentSettingResult {
    fn encode_answer(&self) -> Result<Vec<u8>, dure_hub_protocol::frame::FrameError> {
        dure_hub_protocol::agent_setting::encode(self)
    }

    fn read_answer(reader: &mut impl std::io::Read) -> Option<Self> {
        dure_hub_protocol::agent_setting::read(reader).ok()
    }
}

/// Change the setting, once the request names an agent. `mutes` handles this
/// box's own agents (falling through to the screen for remote ones), `follows`
/// handles pull request following exclusively on this box's backend, and every
/// other setting goes to the screen.
pub fn answer(
    mutes: Option<&dyn AgentMutes>,
    follows: Option<&dyn PullRequestFollows>,
    sink: Option<&AgentSettingSink>,
    agent_id: String,
    setting: AgentSetting,
    permission: &PhonePermission,
) -> HubAgentSettingResult {
    if agent_id.trim().is_empty() {
        return HubAgentSettingResult::refused(
            "The request names no agent",
            AgentSettingRefusal::InvalidRequest,
        );
    }
    if let (Some(mutes), AgentSetting::NotificationsMuted { muted }) = (mutes, &setting)
        && let Some(result) = mutes.set(&agent_id, *muted, SET_BUDGET, permission)
    {
        return result;
    }
    if let AgentSetting::FollowPullRequest { following } = &setting {
        return match follows {
            Some(follows) => follows.set(&agent_id, *following, SET_BUDGET, permission),
            None => HubAgentSettingResult::refused(
                "This computer cannot change pull request following",
                AgentSettingRefusal::ApplyFailed,
            ),
        };
    }
    deliver_or(
        sink,
        AgentSettingRequest { agent_id, setting },
        permission,
        |_| {
            HubAgentSettingResult::refused(
                "This desktop cannot change agent settings",
                AgentSettingRefusal::ScreenUnreachable,
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Recorder(Mutex<Vec<serde_json::Value>>);

    impl Deliver<AgentSettingRequest, HubAgentSettingResult> for Recorder {
        fn deliver(
            &self,
            request: AgentSettingRequest,
            _: &PhonePermission,
        ) -> HubAgentSettingResult {
            self.0
                .lock()
                .unwrap()
                .push(serde_json::to_value(&request).unwrap());
            HubAgentSettingResult::applied()
        }
    }

    const MUTE: AgentSetting = AgentSetting::NotificationsMuted { muted: true };

    /// The screen hears the agent and the setting under the names its
    /// dispatch type reads (`agentSettingWire.ts`).
    #[test]
    fn a_setting_reaches_the_screen_as_the_phone_sent_it() {
        let screen = Recorder::default();

        let result = answer(
            None,
            None,
            Some(&screen),
            "agent-1".to_string(),
            MUTE,
            &PhonePermission::always(),
        );

        assert!(result.applied);
        assert_eq!(
            screen.0.lock().unwrap().as_slice(),
            [serde_json::json!({
                "agent_id": "agent-1",
                "setting": { "kind": "notifications_muted", "muted": true },
            })]
        );
    }

    #[test]
    fn a_request_without_an_agent_stops_at_the_hub() {
        let screen = Recorder::default();

        let result = answer(
            None,
            None,
            Some(&screen),
            "  ".to_string(),
            MUTE,
            &PhonePermission::always(),
        );

        assert!(!result.applied);
        assert_eq!(result.code, Some(AgentSettingRefusal::InvalidRequest));
        assert!(screen.0.lock().unwrap().is_empty());
    }

    /// This box's backend holds the mutes of the agents it runs. Any other
    /// agent's is asked of the screen.
    #[test]
    fn a_mute_is_set_where_it_is_held_and_otherwise_on_the_screen() {
        struct Holds(Mutex<Vec<(String, bool)>>);
        impl AgentMutes for Holds {
            fn held(&self, _: &str) -> Option<bool> {
                None
            }
            fn set(
                &self,
                agent_id: &str,
                muted: bool,
                _: std::time::Duration,
                _: &PhonePermission,
            ) -> Option<HubAgentSettingResult> {
                (agent_id == "own").then(|| {
                    self.0.lock().unwrap().push((agent_id.to_owned(), muted));
                    HubAgentSettingResult::applied()
                })
            }
        }
        let backend = Holds(Mutex::default());
        let screen = Recorder::default();
        for agent_id in ["own", "elsewhere"] {
            let set = answer(
                Some(&backend),
                None,
                Some(&screen),
                agent_id.into(),
                MUTE,
                &PhonePermission::always(),
            );
            assert!(set.applied);
        }
        assert_eq!(*backend.0.lock().unwrap(), [("own".to_owned(), true)]);
        let asked = screen.0.lock().unwrap();
        let asked: Vec<_> = asked.iter().map(|request| &request["agent_id"]).collect();
        assert_eq!(asked, ["elsewhere"]);
    }

    #[test]
    fn pull_request_following_is_answered_by_this_backend_and_never_forwarded_to_the_screen() {
        struct Follows(Mutex<Vec<(String, bool)>>);
        impl PullRequestFollows for Follows {
            fn statuses(
                &self,
                _: &[&str],
                _: Duration,
            ) -> std::collections::HashMap<String, crate::agent_follow_pr::PullRequestStatus>
            {
                Default::default()
            }
            fn set(
                &self,
                agent_id: &str,
                following: bool,
                _: Duration,
                _: &PhonePermission,
            ) -> HubAgentSettingResult {
                self.0
                    .lock()
                    .unwrap()
                    .push((agent_id.to_owned(), following));
                if agent_id == "own" {
                    HubAgentSettingResult::applied()
                } else {
                    HubAgentSettingResult::refused(
                        "This computer has no such agent",
                        AgentSettingRefusal::AgentUnknown,
                    )
                }
            }
        }
        let backend = Follows(Mutex::default());
        let screen = Recorder::default();
        let follow = AgentSetting::FollowPullRequest { following: true };
        assert_eq!(
            answer(
                None,
                Some(&backend),
                Some(&screen),
                "own".into(),
                follow.clone(),
                &PhonePermission::always(),
            ),
            HubAgentSettingResult::applied()
        );
        let unknown = answer(
            None,
            Some(&backend),
            Some(&screen),
            "elsewhere".into(),
            follow.clone(),
            &PhonePermission::always(),
        );
        assert_eq!(unknown.code, Some(AgentSettingRefusal::AgentUnknown));
        assert!(screen.0.lock().unwrap().is_empty());

        let unavailable = answer(
            None,
            None,
            Some(&screen),
            "own".into(),
            follow,
            &PhonePermission::always(),
        );
        assert_eq!(unavailable.code, Some(AgentSettingRefusal::ApplyFailed));
        assert!(screen.0.lock().unwrap().is_empty());
    }

    #[test]
    fn a_desktop_without_a_screen_says_so() {
        let result = answer(
            None,
            None,
            None,
            "agent-1".to_string(),
            MUTE,
            &PhonePermission::always(),
        );

        assert!(!result.applied);
        assert_eq!(result.code, Some(AgentSettingRefusal::ScreenUnreachable));
    }

    /// A paired phone's greeting reaches the screen's side and its answer
    /// comes back framed, the path `mobile/src-tauri` reads.
    #[test]
    fn a_paired_phone_hears_whether_its_setting_was_applied() {
        let screen = std::sync::Arc::new(Recorder::default());
        let hub = crate::test_hub::TestHub::start(|services| {
            services.changing_agent_settings(screen.clone())
        });

        let mut stream = hub.ask(dure_hub_protocol::hello::HubRequest::SetAgentSettingV1 {
            agent_id: "agent-1".to_string(),
            setting: MUTE,
        });
        let result = dure_hub_protocol::agent_setting::read(&mut stream).unwrap();

        assert!(result.applied);
        assert_eq!(screen.0.lock().unwrap().len(), 1);
    }
}
