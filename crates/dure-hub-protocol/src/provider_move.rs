//! An agent that goes on with another provider, as the same agent, from the
//! phone (#2857).
//!
//! # Why requests and a list of their own
//!
//! A provider beside `SwitchSessionAccountV1` would be ignored by an older
//! computer, which would restart the agent on a login of the provider it has.
//! Another provider's logins among `SessionAccountsV1`'s would be offered by
//! an older phone as ordinary accounts. So neither is touched.
//!
//! # Who decides
//!
//! The computer, by the rules of its own menu. A login can be chosen only
//! where its row says so, and a word this phone doesn't know reads as "can't be
//! chosen" or as a failure, never as moved.
//!
//! # What does not cross
//!
//! No permission mode, no consent, and no wish to stop the agent's work: a move
//! from a phone waits for the end of the turn.

use crate::frame::{self, FrameError};
use crate::session_account::{
    AccountSignedOut, AccountUsage, SeparateLimitUsage, lenient_non_empty_string,
    lenient_signed_out, lenient_unix_ms,
};
use crate::versioned::{Document, DocumentError};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The version this build speaks.
pub const HUB_PROVIDER_MOVE_VERSION: u16 = 1;

/// One answer's limit: it grows with the number of logins, as
/// [`crate::session_account::MAX_SESSION_ACCOUNT_BYTES`] does.
pub const MAX_PROVIDER_MOVE_BYTES: usize = 64 * 1024;

/// What the agent does once it moved.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AfterMove {
    /// Goes on with the turn that its login stopped, at a limit or signed out.
    GoesOn,
    /// Waits for the person's next message.
    WaitsForMessage,
    /// Works now: it moves when the turn ends.
    WhenTurnEnds,
    /// One a newer computer names.
    #[default]
    #[serde(other)]
    Other,
}

/// A login of the other provider.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderMoveLogin {
    /// Absent is that provider's default login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Nothing names this login: the phone does, with its id.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unnamed: bool,
    /// The person may choose it. Absent is no.
    #[serde(default)]
    pub selectable: bool,
    /// Why not, as a code. The phone has a sentence for one it doesn't know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<AccountUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub separate_limits: Vec<SeparateLimitUsage>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_signed_out"
    )]
    pub signed_out: Option<AccountSignedOut>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_unix_ms"
    )]
    pub login_expires_at_ms: Option<i64>,
    /// The project whose accounts leave this login out.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_non_empty_string"
    )]
    pub outside_project: Option<String>,
}

/// A move that waits for the end of the turn, whoever asked for it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct WaitingProviderMove {
    /// The backend's name for exactly this change. Cancel sends it back.
    pub change_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
}

/// Where the agent can go on, and what keeps it from that.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderMoveOffer {
    pub agent_id: String,
    pub from_provider: String,
    pub to_provider: String,
    #[serde(default)]
    pub after: AfterMove,
    /// Why no login can be chosen, as a code. Its sentence stands in place of
    /// the logins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    #[serde(default)]
    pub logins: Vec<ProviderMoveLogin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<WaitingProviderMove>,
    /// Why the last move that waited was not made, for a person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// The same reason as a word the phone may have its own sentence for:
    /// `at_limit`, `folder_untrusted` or `still_working`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_code: Option<String>,
}

/// What the computer did with the question.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderMoveOutcome {
    /// A read.
    Listed,
    /// The agent is on the provider now, under the `session_id` beside it.
    Moved,
    /// It moves when the turn ends.
    Scheduled,
    /// Still on its way. The same `action_id` reaches the same move.
    InProgress,
    /// The waiting move was taken back.
    Cancelled,
    /// The agent was no longer on the provider that the person saw. Nothing
    /// was changed; `provider` says where it is.
    AlreadyElsewhere,
    /// The other provider asks whether to trust the folder first, under
    /// `folder_operation_id`.
    AsksFolder,
    /// Nothing changed. `code` says why.
    Refused,
    /// One a newer computer names. Never read as moved.
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubProviderMoveResult {
    /// The computer's window leaves it out: it speaks its own build's version.
    #[serde(default = "this_version")]
    pub hub_provider_move_version: u16,
    pub outcome: ProviderMoveOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<ProviderMoveOffer>,
    /// The provider the agent is on after this answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// The session it runs in after this answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_operation_id: Option<String>,
    /// A sentence for a person. The phone branches on `code`, not on this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

fn this_version() -> u16 {
    HUB_PROVIDER_MOVE_VERSION
}

impl HubProviderMoveResult {
    #[must_use]
    pub fn answered(outcome: ProviderMoveOutcome) -> Self {
        Self {
            hub_provider_move_version: HUB_PROVIDER_MOVE_VERSION,
            outcome,
            offer: None,
            provider: None,
            session_id: None,
            folder_operation_id: None,
            detail: None,
            code: None,
        }
    }

    #[must_use]
    pub fn refused(detail: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            detail: Some(detail.into()),
            code: Some(code.into()),
            ..Self::answered(ProviderMoveOutcome::Refused)
        }
    }
}

/// Hub side: one answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode(result: &HubProviderMoveResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_PROVIDER_MOVE_BYTES)
}

/// Phone side: read the answer. A version this build does not speak is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read<R: Read>(reader: &mut R) -> Result<HubProviderMoveResult, DocumentError> {
    DOCUMENT.read(reader, MAX_PROVIDER_MOVE_BYTES)
}

const DOCUMENT: Document = Document {
    name: "provider move answer",
    field: "hub_provider_move_version",
    version: HUB_PROVIDER_MOVE_VERSION,
    unreadable: "Could not read the provider move answer",
};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parsed(value: serde_json::Value) -> HubProviderMoveResult {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn an_answer_crosses_whole() {
        let result = HubProviderMoveResult {
            offer: Some(ProviderMoveOffer {
                agent_id: "agent-1".into(),
                from_provider: "claude".into(),
                to_provider: "codex".into(),
                after: AfterMove::GoesOn,
                logins: vec![ProviderMoveLogin {
                    account_id: Some("work".into()),
                    selectable: true,
                    ..Default::default()
                }],
                waiting: Some(WaitingProviderMove {
                    change_id: "change-1".into(),
                    account_id: None,
                }),
                ..Default::default()
            }),
            session_id: Some("session-2".into()),
            ..HubProviderMoveResult::answered(ProviderMoveOutcome::Listed)
        };
        assert_eq!(
            read(&mut encode(&result).unwrap().as_slice()).unwrap(),
            result
        );
    }

    /// Whatever a newer computer says that this phone doesn't know, it neither
    /// offers a login by it nor takes the agent for moved.
    #[test]
    fn an_unknown_word_never_offers_or_moves() {
        let answer = parsed(json!({
            "outcome": "moved_by_a_later_rule",
            "offer": {
                "agent_id": "a", "from_provider": "claude", "to_provider": "codex",
                "after": "something_new",
                "logins": [{ "account_id": "x", "reason": "a_later_reason", "signed_out": 7 }],
            },
        }));
        assert_eq!(answer.outcome, ProviderMoveOutcome::Other);
        let offer = answer.offer.unwrap();
        assert_eq!(offer.after, AfterMove::Other);
        assert!(!offer.logins[0].selectable);
        assert_eq!(offer.logins[0].signed_out, None);
    }

    #[test]
    fn a_window_leaves_the_version_to_its_build() {
        assert_eq!(
            parsed(json!({ "outcome": "moved" })).hub_provider_move_version,
            HUB_PROVIDER_MOVE_VERSION
        );
    }
}
