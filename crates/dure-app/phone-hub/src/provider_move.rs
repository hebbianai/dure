//! A phone asked where one agent can go on with another provider, or pressed on
//! it (#2857).
//!
//! The desktop client answers, like [`super::session_account`]: the logins it
//! would offer, the move and its Cancel are its own menu's. Decided here is only
//! that a press names itself, the agent and what it goes to.

use super::roundtrip::{Deliver, deliver_or};
use crate::permission::PhonePermission;
use dure_hub_protocol::provider_move::{HubProviderMoveResult, ProviderMoveOutcome};
use serde::Serialize;

/// What the screen is asked. A read when `press` is absent.
#[derive(Clone, Debug, Serialize)]
pub struct ProviderMoveRequest {
    /// The hmux session id from the catalog.
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub press: Option<ProviderMovePress>,
}

/// One press on the phone. A retry with the same `action_id` reaches the same
/// press.
#[derive(Clone, Debug, Serialize)]
pub struct ProviderMovePress {
    pub action_id: String,
    pub agent_id: String,
    pub wish: ProviderMoveWish,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProviderMoveWish {
    Move {
        from_provider: String,
        to_provider: String,
        /// `None` is that provider's default login.
        account_id: Option<String>,
    },
    Cancel {
        change_id: String,
    },
}

impl ProviderMovePress {
    fn names_all(&self) -> bool {
        let named = |value: &String| !value.trim().is_empty();
        named(&self.action_id)
            && named(&self.agent_id)
            && match &self.wish {
                ProviderMoveWish::Move {
                    from_provider,
                    to_provider,
                    account_id,
                } => {
                    named(from_provider)
                        && named(to_provider)
                        && account_id.as_ref().is_none_or(named)
                }
                ProviderMoveWish::Cancel { change_id } => named(change_id),
            }
    }
}

/// The side that moves agents: the desktop screen.
pub type ProviderMoveSink = dyn Deliver<ProviderMoveRequest, HubProviderMoveResult>;

/// Round trips still waiting for the screen. The rules are [`super::roundtrip`]'s.
pub type PendingProviderMove = super::roundtrip::PendingRoundTrips<HubProviderMoveResult>;

impl super::roundtrip::RoundTrip for HubProviderMoveResult {
    const PREFIX: &'static str = "provider-move";
    const EVENT: &'static str = "hub://provider-move";

    fn undeliverable() -> Self {
        Self::refused(
            "Could not forward the request to the desktop client",
            "screen_unreachable",
        )
    }

    /// Past the deadline the move may still be running, so this is no refusal.
    fn timed_out() -> Self {
        Self::answered(ProviderMoveOutcome::InProgress)
    }
}

/// The answer as it crosses the screen link, in the codec the phone reads.
impl super::screen_link::ScreenKind for HubProviderMoveResult {
    fn encode_answer(&self) -> Result<Vec<u8>, dure_hub_protocol::frame::FrameError> {
        dure_hub_protocol::provider_move::encode(self)
    }

    fn read_answer(reader: &mut impl std::io::Read) -> Option<Self> {
        dure_hub_protocol::provider_move::read(reader).ok()
    }
}

/// Read where the agent can go on, or carry out one press.
pub fn answer(
    sink: Option<&ProviderMoveSink>,
    session_id: String,
    press: Option<ProviderMovePress>,
    permission: &PhonePermission,
) -> HubProviderMoveResult {
    if press.as_ref().is_some_and(|press| !press.names_all()) {
        return HubProviderMoveResult::refused(
            "The request does not name the agent and where it goes",
            "invalid_request",
        );
    }
    deliver_or(
        sink,
        ProviderMoveRequest { session_id, press },
        permission,
        |_| {
            HubProviderMoveResult::refused(
                "This desktop cannot move agents to another provider",
                "unavailable",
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

    impl Deliver<ProviderMoveRequest, HubProviderMoveResult> for Recorder {
        fn deliver(
            &self,
            request: ProviderMoveRequest,
            _: &PhonePermission,
        ) -> HubProviderMoveResult {
            self.0
                .lock()
                .unwrap()
                .push(serde_json::to_value(request).unwrap());
            HubProviderMoveResult::answered(ProviderMoveOutcome::Scheduled)
        }
    }

    fn press(wish: ProviderMoveWish) -> Option<ProviderMovePress> {
        Some(ProviderMovePress {
            action_id: "press-1".into(),
            agent_id: "agent-1".into(),
            wish,
        })
    }

    /// The window gets exactly what the person saw and pressed.
    #[test]
    fn a_press_reaches_the_window_as_it_was_made() {
        let window = Recorder::default();
        let ask = |press| answer(Some(&window), "s".into(), press, &PhonePermission::always());
        ask(None);
        ask(press(ProviderMoveWish::Move {
            from_provider: "claude".into(),
            to_provider: "codex".into(),
            account_id: None,
        }));
        ask(press(ProviderMoveWish::Cancel {
            change_id: "change-1".into(),
        }));
        assert_eq!(
            *window.0.lock().unwrap(),
            [
                serde_json::json!({ "session_id": "s" }),
                serde_json::json!({ "session_id": "s", "press": {
                    "action_id": "press-1", "agent_id": "agent-1",
                    "wish": { "kind": "move", "from_provider": "claude", "to_provider": "codex", "account_id": null },
                } }),
                serde_json::json!({ "session_id": "s", "press": {
                    "action_id": "press-1", "agent_id": "agent-1",
                    "wish": { "kind": "cancel", "change_id": "change-1" },
                } }),
            ]
        );
    }

    #[test]
    fn a_press_that_leaves_something_out_reaches_no_window() {
        let window = Recorder::default();
        let refused = answer(
            Some(&window),
            "s".into(),
            press(ProviderMoveWish::Cancel {
                change_id: " ".into(),
            }),
            &PhonePermission::always(),
        );
        assert_eq!(refused.code.as_deref(), Some("invalid_request"));
        assert!(window.0.lock().unwrap().is_empty());
    }
}
