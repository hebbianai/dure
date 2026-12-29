//! One per-agent setting the person changes from the phone.
//!
//! # Why the desktop screen applies it
//!
//! These settings are fields of the desktop's Agent record, which the
//! desktop client owns and saves (`agentNotificationMute.ts` owns the mute).
//! The hub carries the request there and the answer back, like
//! `session_account`; a Rust copy of the record would be a second owner that
//! drifts from the menus that change it on the desktop.
//!
//! # Why one request for every setting
//!
//! Each setting is the same round trip: name the agent, set one value, hear
//! whether it was applied. A closed [`AgentSetting`] lets the next setting add
//! a kind instead of another request, sink and round trip. A desktop lists
//! the kinds it applies on each row (`SessionPresentation::agent_settings`,
//! and `go_on_with_model` for the model it offers), so a phone never sends a
//! kind the desktop cannot read: an unknown kind fails the whole greeting.
//!
//! # Why no press name
//!
//! A setting carries the value it sets, never a toggle, so a retry after a
//! lost answer sets the same value again. Unlike `StartAgent`, it needs no
//! `action_id`. [`AgentSetting::GoOnWithModel`] also tells the agent to go
//! on; it names the stop it answers, and an agent is told once for a stop.

use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use crate::versioned::{Document, DocumentError};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The version this build speaks.
pub const HUB_AGENT_SETTING_VERSION: u16 = 1;

/// A setting and the value to give it. The tag is the kind a desktop lists
/// in `SessionPresentation::agent_settings`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentSetting {
    /// Silence the agent's desktop notifications and phone alerts. Attention
    /// is unchanged: the agent still reaches Next up and Needs you.
    NotificationsMuted { muted: bool },
    /// Keep the agent on its account: at a usage limit its backend's
    /// recovery waits for the reset instead of moving it to another account.
    /// The same pin as `dure runs recovery` and the desktop's account menu.
    RecoveryPinned { pinned: bool },
    /// Follow the agent's pull request for failed checks and review feedback
    /// (#3272). The same switch as `dure runs follow-pr` and the desktop's
    /// agent menu.
    FollowPullRequest { following: bool },
    /// Change an agent that a limit stopped to the `model` its row offers
    /// (`SessionPresentation::go_on_with_model`), then tell it to go on from
    /// that `stop` (#4621). `applied` says the desktop took the press; the
    /// row says what comes of it for as long as the agent stands at that
    /// stop, since the agent may have to start again.
    GoOnWithModel { stop: String, model: String },
}

/// Why a desktop did not apply a setting. The phone words each one itself;
/// a reason a newer desktop adds reads as [`AgentSettingRefusal::Unknown`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentSettingRefusal {
    /// The request names no agent.
    InvalidRequest,
    /// The desktop has no such agent.
    AgentUnknown,
    /// The request could not reach the desktop client: Dure is not open.
    ScreenUnreachable,
    /// The desktop client did not answer in time. It may still apply it.
    ScreenSilent,
    /// The desktop client tried and could not apply it, for example because
    /// the agent's backend did not answer. Asking again is safe.
    ApplyFailed,
    /// The agent has no branch of its own whose pull request can be followed.
    NoBranch,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubAgentSettingResult {
    pub hub_agent_setting_version: u16,
    /// The agent now has the value asked for. Asking for the value it
    /// already had is applied too.
    pub applied: bool,
    /// A sentence for a person. The phone branches on `code`, not on this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<AgentSettingRefusal>,
}

impl HubAgentSettingResult {
    #[must_use]
    pub fn applied() -> Self {
        Self {
            hub_agent_setting_version: HUB_AGENT_SETTING_VERSION,
            applied: true,
            detail: None,
            code: None,
        }
    }

    #[must_use]
    pub fn refused(detail: impl Into<String>, code: AgentSettingRefusal) -> Self {
        Self {
            hub_agent_setting_version: HUB_AGENT_SETTING_VERSION,
            applied: false,
            detail: Some(detail.into()),
            code: Some(code),
        }
    }
}

/// Hub side: one answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode(result: &HubAgentSettingResult) -> Result<Vec<u8>, FrameError> {
    // A flag and two short strings: the greeting's limit is plenty.
    frame::encode(result, MAX_HELLO_BYTES)
}

/// Phone side: read the answer. A version this build does not speak is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read<R: Read>(reader: &mut R) -> Result<HubAgentSettingResult, DocumentError> {
    DOCUMENT.read(reader, MAX_HELLO_BYTES)
}

const DOCUMENT: Document = Document {
    name: "setting answer",
    field: "hub_agent_setting_version",
    version: HUB_AGENT_SETTING_VERSION,
    unreadable: "Could not read the setting answer",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_round_trip_between_the_two_halves() {
        for sent in [
            HubAgentSettingResult::applied(),
            HubAgentSettingResult::refused("No such agent", AgentSettingRefusal::AgentUnknown),
            HubAgentSettingResult::refused(
                "The agent's backend did not answer",
                AgentSettingRefusal::ApplyFailed,
            ),
            HubAgentSettingResult::refused(
                "This agent has no branch to follow.",
                AgentSettingRefusal::NoBranch,
            ),
        ] {
            let framed = encode(&sent).expect("encode");
            assert_eq!(read(&mut framed.as_slice()).expect("read"), sent);
        }
    }

    /// The tag is the kind the catalog lists, so the phone checks the
    /// capability and builds the request from the same word.
    #[test]
    fn a_setting_is_tagged_with_the_kind_the_catalog_lists() {
        for (setting, wire) in [
            (
                AgentSetting::NotificationsMuted { muted: true },
                serde_json::json!({ "kind": "notifications_muted", "muted": true }),
            ),
            (
                AgentSetting::RecoveryPinned { pinned: false },
                serde_json::json!({ "kind": "recovery_pinned", "pinned": false }),
            ),
            (
                AgentSetting::FollowPullRequest { following: true },
                serde_json::json!({ "kind": "follow_pull_request", "following": true }),
            ),
            (
                AgentSetting::GoOnWithModel {
                    stop: "turn-4".into(),
                    model: "gemini-4-neon".into(),
                },
                serde_json::json!({
                    "kind": "go_on_with_model", "stop": "turn-4", "model": "gemini-4-neon",
                }),
            ),
        ] {
            assert_eq!(serde_json::to_value(&setting).unwrap(), wire);
            assert_eq!(
                serde_json::from_value::<AgentSetting>(wire).unwrap(),
                setting
            );
        }
    }

    /// The phone reads each reason by its word; one a newer desktop adds
    /// still reads as a refusal, not a broken answer.
    #[test]
    fn a_refusal_keeps_its_word_and_a_newer_one_reads_as_unknown() {
        let framed = encode(&HubAgentSettingResult::refused(
            "Dure is not open",
            AgentSettingRefusal::ScreenUnreachable,
        ))
        .expect("encode");
        let payload = frame::read_bytes(&mut framed.as_slice(), MAX_HELLO_BYTES).expect("frame");
        let wire: serde_json::Value = serde_json::from_slice(&payload).expect("json");
        assert_eq!(wire["code"], "screen_unreachable");

        let newer = frame::encode(
            &serde_json::json!({
                "hub_agent_setting_version": HUB_AGENT_SETTING_VERSION,
                "applied": false,
                "code": "a_later_reason",
            }),
            MAX_HELLO_BYTES,
        )
        .expect("encode");
        assert_eq!(
            read(&mut newer.as_slice()).expect("read").code,
            Some(AgentSettingRefusal::Unknown)
        );
    }

    #[test]
    fn a_newer_answer_is_refused_rather_than_guessed() {
        let framed = frame::encode(
            &serde_json::json!({
                "hub_agent_setting_version": HUB_AGENT_SETTING_VERSION + 1,
                "applied": true,
            }),
            MAX_HELLO_BYTES,
        )
        .expect("encode");

        assert!(matches!(
            read(&mut framed.as_slice()),
            Err(DocumentError::UnsupportedVersion { .. })
        ));
    }
}
