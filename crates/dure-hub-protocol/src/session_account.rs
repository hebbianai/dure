//! One session's provider account, read and switched from the phone.
//!
//! # Why the desktop screen answers
//!
//! Switching an account is the desktop account selector's transition: it
//! restarts the provider on the same conversation, and when a turn is running
//! it queues the switch until that turn ends instead of interrupting it. That
//! transition, its deferred intent and its recovery live in the desktop
//! client. The hub only carries the question there and the answer back, like
//! `start_agent` — a second implementation would drift from the selector, and
//! the drift would surface as a session that lost its settings on one path
//! only.
//!
//! # Why one answer document for both questions
//!
//! A switch answers with the accounts as they stand after it, so the sheet
//! that asked redraws from the same shape it opened with. A read is the same
//! document with the outcome `listed`.
//!
//! # Why the restart is confirmed in the request
//!
//! A switch restarts the provider process. `dure runs switch-account` only
//! previews unless `--confirm-restart` is given; the phone's request carries
//! the same confirmation as a field, and the hub refuses a switch without it
//! before the desktop ever hears of it.
//!
//! # What does not cross
//!
//! Account ids, the labels the desktop already draws, usage percentages, the
//! provider's names for its separate limits (a model name) and whether an
//! agent ran on the account through Dure. Never a
//! profile directory, credential file, token, or anything else that
//! would let the phone act as the account.
//!
//! # Why a separate version
//!
//! Like `launch_offer`, so a phone that meets a desktop speaking another
//! version of this document loses this sheet only, not the session list.
//!
//! # Why separate limits, `agent_ran` and `unnamed` did not change the version
//!
//! Each is optional beside `usage`. A phone built before them ignores the
//! fields and still draws the headline, and an unnamed login by the label
//! the desktop wrote for it. A desktop built before them sends none, which
//! reads as "no separate limit in use", "not known whether an agent ran" and
//! "named by its label". Neither side claims anything the other did not say.
//! The optional `session_id` also keeps version 1: older phones ignore it
//! and older computers omit it, leaving the phone on the session it asked about.

use crate::frame::{self, FrameError};
use crate::versioned::{Document, DocumentError};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The version this build speaks.
pub const HUB_SESSION_ACCOUNT_VERSION: u16 = 1;

/// One answer's limit. The document grows with the number of registered
/// accounts, so it does not share the greeting's 8 KiB.
pub const MAX_SESSION_ACCOUNT_BYTES: usize = 64 * 1024;

/// Which provider window a usage reading describes.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UsageWindow {
    /// The short (five-hour) window.
    FiveHour,
    /// The weekly window. Shown instead of the short one when it binds.
    Weekly,
}

/// The limit reading the desktop's account selector draws for one account.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountUsage {
    /// 0–100, rounded the way the desktop draws it.
    pub used_percent: u8,
    pub window: UsageWindow,
    /// Time until that window resets, in the desktop's compact duration form:
    /// one or two `<n>d`, `<n>h` or `<n>m` tokens separated by a space
    /// (`"3h 40m"`). Absent when the provider did not report a reset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_in: Option<String>,
}

/// A limit the provider keeps beside the account's general one, such as one
/// model's own weekly window. It can be used up while the general window
/// still has room, so an account that looks free can still refuse that model.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeparateLimitUsage {
    /// The provider's name for the limit: a model name, or the provider's own
    /// key for a window the desktop does not know. Absent when the provider
    /// gave none; the phone names it in its own language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 0–100, rounded the way the desktop draws it.
    pub used_percent: u8,
    /// The period the limit covers. Absent when the provider does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<UsageWindow>,
    /// Time until the limit resets, in [`AccountUsage::resets_in`]'s form.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_in: Option<String>,
}

/// The last signed-out fact the paired computer observed for this account.
/// Facts only — never a guess about why the sign-in ended.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AccountSignedOutObservation {
    LoginRefused,
    LoginExpired,
    NotSignedIn,
    NoStoredLogin,
    /// An observation a newer desktop recorded.
    #[serde(other)]
    Other,
}

/// Maximum epoch milliseconds accepted for a timestamp (matches `catalog.rs::known_unix_ms`).
const MAX_KNOWN_UNIX_MS: i64 = 8_640_000_000_000_000;

/// Reads `signed_out` leniently so an unfamiliar or malformed value on one
/// account counts as absent instead of failing the entire account list.
pub(crate) fn lenient_signed_out<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<AccountSignedOut>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    let since_ms = object
        .get("since_ms")
        .and_then(serde_json::Value::as_i64)
        .filter(|ms| (1..=MAX_KNOWN_UNIX_MS).contains(ms));
    let last_seen = object.get("last_seen").and_then(|raw| {
        if raw.is_string() {
            serde_json::from_value::<AccountSignedOutObservation>(raw.clone()).ok()
        } else {
            None
        }
    });
    Ok(Some(AccountSignedOut {
        since_ms,
        last_seen,
    }))
}

/// Reads an optional epoch millisecond timestamp leniently so an unfamiliar or
/// malformed value on one account counts as absent instead of failing the list.
pub(crate) fn lenient_unix_ms<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<i64>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_i64()
        .filter(|ms| (1..=MAX_KNOWN_UNIX_MS).contains(ms)))
}

/// Reads an optional non-empty string leniently so an unfamiliar or malformed
/// value on one account counts as absent instead of failing the list.
pub(crate) fn lenient_non_empty_string<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned))
}

/// What the person read before confirming an account switch outside a
/// project's allowed accounts (#4643 Step B): the agent, the project (id and
/// shown name), and a fingerprint of the project's allowed-account set at the
/// time the list was read.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct OutsideProjectConfirm {
    /// The agent whose account is switching.
    pub agent_id: String,
    /// The project whose allowed-account set was read.
    pub project_id: String,
    /// The project's display name as the person read it.
    pub project_name: String,
    /// Opaque fingerprint of the project's allowed-account set when read.
    pub set_tag: String,
}

impl OutsideProjectConfirm {
    /// True when every field names a non-empty value.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        !self.agent_id.trim().is_empty()
            && !self.project_id.trim().is_empty()
            && !self.project_name.trim().is_empty()
            && !self.set_tag.trim().is_empty()
    }
}

/// Reads `outside_project_confirm` leniently so an unfamiliar or malformed
/// value on one account counts as absent (unpressable Step A) instead of
/// failing the entire account list.
fn lenient_outside_project_confirm<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<OutsideProjectConfirm>, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    let Some(object) = value.as_object() else {
        return Ok(None);
    };
    let field = |key: &str| {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let (Some(agent_id), Some(project_id), Some(project_name), Some(set_tag)) = (
        field("agent_id"),
        field("project_id"),
        field("project_name"),
        field("set_tag"),
    ) else {
        return Ok(None);
    };
    Ok(Some(OutsideProjectConfirm {
        agent_id,
        project_id,
        project_name,
        set_tag,
    }))
}

/// Present when the paired computer observed this account signed out.
/// Absent when signed in or unknown, and from an older desktop.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountSignedOut {
    /// Epoch milliseconds when this signed-out stretch was first observed.
    /// Absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<i64>,
    /// The last signed-out fact observed. Absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<AccountSignedOutObservation>,
}

/// One account the desktop's selector offers for this session's provider.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionAccountChoice {
    /// The id to send back to select it. Absent is the provider's default
    /// account, which has no registered id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// The name the desktop's selector shows. Absent for the provider's
    /// default account, which the phone names in its own language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The session runs on this account now.
    #[serde(default)]
    pub current: bool,
    /// A switch to this account is queued behind the running turn.
    #[serde(default)]
    pub pending: bool,
    /// Absent when nothing was observed. Never filled with 0 or 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<AccountUsage>,
    /// The separate limits in use beside `usage`, as the desktop's account
    /// rows list them. Empty when none is, or from a desktop that predates
    /// them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub separate_limits: Vec<SeparateLimitUsage>,
    /// Whether the backend that hosts the session ran an agent on this
    /// account through Dure. A new session on one no agent ran on may open
    /// on the provider's one-time notices, which wait for a person. Absent
    /// when the computer does not know: an older desktop or backend, or the
    /// default account, which has no registered id. Absent never means "no".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_ran: Option<bool>,
    /// Nothing names this login (no account name, policy or folder name), so
    /// the phone names it in its own language with its id; `label` then says
    /// the same in the desktop's language, for a phone that predates this.
    /// Absent is false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unnamed: bool,
    /// Present when the paired computer observed this account signed out.
    /// Absent when signed in or unknown, and from an older desktop.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_signed_out"
    )]
    pub signed_out: Option<AccountSignedOut>,
    /// Epoch milliseconds when the provider says this sign-in ends (for
    /// example, Claude's `loginExpiresAt`), when known and still signed in.
    /// Absent when signed out, unknown, or from an older desktop.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_unix_ms"
    )]
    pub login_expires_at_ms: Option<i64>,
    /// Present when the session's project restricts its allowed accounts and
    /// this account is not in that set; carries the project's display name.
    /// Absent when allowed, unrestricted, or from an older desktop.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_non_empty_string"
    )]
    pub outside_project: Option<String>,
    /// Present when this computer's main window can carry out a confirmed
    /// switch to this outside-project account from an allowed phone (#4643
    /// Step B). Absent when allowed, when no main window serves this hub,
    /// or from a desktop that predates Step B. On a remote server that goes
    /// by another computer's key, the phone learns that on refusal.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_outside_project_confirm"
    )]
    pub outside_project_confirm: Option<OutsideProjectConfirm>,
}

/// What the desktop did with the question.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionAccountOutcome {
    /// A read: here are the accounts.
    Listed,
    /// The session now runs on the chosen account, same conversation.
    Switched,
    /// A turn is running; the switch happens when it ends.
    Scheduled,
    /// The switch is still running on the desktop. Asking again with the same
    /// `action_id` reaches the same switch rather than starting another.
    InProgress,
    /// Nothing changed. `code` says why.
    Refused,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubSessionAccountResult {
    pub hub_session_account_version: u16,
    pub outcome: SessionAccountOutcome,
    /// The session the agent runs in after this answer.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_non_empty_string"
    )]
    pub session_id: Option<String>,
    /// The accounts as they stand after this answer. Empty on a refusal that
    /// could not read them.
    #[serde(default)]
    pub accounts: Vec<SessionAccountChoice>,
    /// A sentence for a person. The screen branches on `code`, not on this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

impl HubSessionAccountResult {
    #[must_use]
    pub fn answered(outcome: SessionAccountOutcome, accounts: Vec<SessionAccountChoice>) -> Self {
        Self {
            hub_session_account_version: HUB_SESSION_ACCOUNT_VERSION,
            outcome,
            session_id: None,
            accounts,
            detail: None,
            code: None,
        }
    }

    #[must_use]
    pub fn refused(detail: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            hub_session_account_version: HUB_SESSION_ACCOUNT_VERSION,
            outcome: SessionAccountOutcome::Refused,
            session_id: None,
            accounts: Vec::new(),
            detail: Some(detail.into()),
            code: Some(code.into()),
        }
    }
}

/// Hub side: one answer as a frame.
///
/// # Errors
/// When serialization fails or the answer exceeds the frame limit.
pub fn encode(result: &HubSessionAccountResult) -> Result<Vec<u8>, FrameError> {
    frame::encode(result, MAX_SESSION_ACCOUNT_BYTES)
}

/// Phone side: read the answer. A version this build does not speak is refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is unreadable.
pub fn read<R: Read>(reader: &mut R) -> Result<HubSessionAccountResult, DocumentError> {
    DOCUMENT.read(reader, MAX_SESSION_ACCOUNT_BYTES)
}

const DOCUMENT: Document = Document {
    name: "account answer",
    field: "hub_session_account_version",
    version: HUB_SESSION_ACCOUNT_VERSION,
    unreadable: "Could not read the account answer",
};

#[cfg(test)]
mod tests {
    use super::*;

    fn choices() -> Vec<SessionAccountChoice> {
        vec![
            SessionAccountChoice {
                account_id: None,
                label: None,
                current: false,
                pending: false,
                usage: None,
                separate_limits: Vec::new(),
                agent_ran: None,
                unnamed: false,
                signed_out: None,
                login_expires_at_ms: None,
                outside_project: None,
                outside_project_confirm: None,
            },
            SessionAccountChoice {
                account_id: Some("account-work".to_string()),
                label: Some("Work".to_string()),
                current: true,
                pending: false,
                usage: Some(AccountUsage {
                    used_percent: 40,
                    window: UsageWindow::Weekly,
                    resets_in: Some("2d 4h".to_string()),
                }),
                separate_limits: vec![
                    SeparateLimitUsage {
                        name: Some("Fable 5.1".to_string()),
                        used_percent: 100,
                        window: Some(UsageWindow::Weekly),
                        resets_in: Some("1d 2h".to_string()),
                    },
                    SeparateLimitUsage {
                        name: None,
                        used_percent: 7,
                        window: None,
                        resets_in: None,
                    },
                ],
                agent_ran: Some(true),
                unnamed: false,
                signed_out: None,
                login_expires_at_ms: Some(1_800_000_000_000),
                outside_project: None,
                outside_project_confirm: None,
            },
            SessionAccountChoice {
                account_id: Some("account-spare".to_string()),
                label: Some("Spare".to_string()),
                current: false,
                pending: true,
                usage: Some(AccountUsage {
                    used_percent: 12,
                    window: UsageWindow::FiveHour,
                    resets_in: None,
                }),
                separate_limits: Vec::new(),
                agent_ran: Some(false),
                unnamed: true,
                signed_out: Some(AccountSignedOut {
                    since_ms: Some(1_700_000_000_000),
                    last_seen: Some(AccountSignedOutObservation::LoginRefused),
                }),
                login_expires_at_ms: None,
                outside_project: Some("Client Project".to_string()),
                outside_project_confirm: Some(OutsideProjectConfirm {
                    agent_id: "agent-1".to_string(),
                    project_id: "project-1".to_string(),
                    project_name: "Client Project".to_string(),
                    set_tag: "v1:abc123".to_string(),
                }),
            },
        ]
    }

    #[test]
    fn the_session_crosses_with_the_accounts_and_an_older_phone_ignores_it() {
        #[derive(Deserialize)]
        struct OlderAnswer {
            hub_session_account_version: u16,
            outcome: SessionAccountOutcome,
            accounts: Vec<SessionAccountChoice>,
            detail: Option<String>,
            code: Option<String>,
        }
        let mut answer = serde_json::to_value(HubSessionAccountResult::answered(
            SessionAccountOutcome::Switched,
            choices(),
        ))
        .unwrap();
        answer["session_id"] = serde_json::json!("next");
        let framed = frame::encode(&answer, MAX_SESSION_ACCOUNT_BYTES).unwrap();
        let received = read(&mut framed.as_slice()).unwrap();
        assert_eq!(serde_json::to_value(&received).unwrap(), answer);
        let old: OlderAnswer =
            serde_json::from_value(serde_json::to_value(received).unwrap()).unwrap();
        assert_eq!(old.hub_session_account_version, 1);
        assert_eq!(old.outcome, SessionAccountOutcome::Switched);
        assert_eq!(old.accounts, choices());
        assert_eq!((old.detail, old.code), (None, None));
    }

    #[test]
    fn an_absent_or_malformed_session_never_costs_the_account_list() {
        let sent = HubSessionAccountResult::answered(SessionAccountOutcome::Listed, choices());
        let mut answer = serde_json::to_value(&sent).unwrap();
        assert!(answer.get("session_id").is_none());
        assert_eq!(read(&mut encode(&sent).unwrap().as_slice()).unwrap(), sent);
        for invalid in [
            serde_json::Value::Null,
            serde_json::json!("  "),
            serde_json::json!({}),
        ] {
            answer["session_id"] = invalid;
            let framed = frame::encode(&answer, MAX_SESSION_ACCOUNT_BYTES).unwrap();
            assert_eq!(read(&mut framed.as_slice()).unwrap(), sent);
        }
    }

    #[test]
    fn an_answer_round_trips_between_the_two_halves() {
        let sent = HubSessionAccountResult::answered(SessionAccountOutcome::Scheduled, choices());
        let framed = encode(&sent).expect("encode");
        assert_eq!(read(&mut framed.as_slice()).expect("read"), sent);
    }

    /// The default account has neither id nor name; writing `null` would read
    /// the same, but leaving them out keeps the document honest about there
    /// being nothing.
    #[test]
    fn the_default_account_carries_no_id() {
        let value = serde_json::to_value(&choices()[0]).expect("to value");
        assert!(value.get("account_id").is_none());
        assert!(value.get("label").is_none());
        assert!(value.get("usage").is_none());
        assert!(value.get("separate_limits").is_none());
        assert!(value.get("agent_ran").is_none());
        assert!(value.get("unnamed").is_none());
        assert!(value.get("signed_out").is_none());
        assert!(value.get("login_expires_at_ms").is_none());
        assert!(value.get("outside_project").is_none());
    }

    /// An unnamed login says so; a named one leaves the field out, which an
    /// older phone and a newer one both read as named.
    #[test]
    fn only_an_unnamed_login_carries_the_mark() {
        let [_, named, unnamed] = <[_; 3]>::try_from(choices()).expect("three");
        assert!(
            serde_json::to_value(&named)
                .expect("to value")
                .get("unnamed")
                .is_none()
        );
        assert_eq!(
            serde_json::to_value(&unnamed).expect("to value")["unnamed"],
            serde_json::json!(true)
        );
        let older: SessionAccountChoice =
            serde_json::from_str(r#"{"account_id":"a","label":"A"}"#).expect("parse");
        assert!(!older.unnamed);
    }

    /// A model's own weekly window crosses with the provider's name for it,
    /// and a limit the provider neither named nor gave a period stays
    /// without either rather than borrowing one.
    #[test]
    fn a_separate_limit_carries_only_what_the_provider_said() {
        let value = serde_json::to_value(&choices()[1]).expect("to value");
        assert_eq!(
            value["separate_limits"],
            serde_json::json!([
                { "name": "Fable 5.1", "used_percent": 100, "window": "weekly", "resets_in": "1d 2h" },
                { "used_percent": 7 },
            ])
        );
    }

    /// Separate limits are optional beside the headline, so both sides of a
    /// pairing may predate them: a desktop that sends none reads as no limit
    /// in use, and a reader ignores fields it does not know.
    #[test]
    fn separate_limits_need_no_new_version() {
        let older_desktop = serde_json::json!({
            "hub_session_account_version": HUB_SESSION_ACCOUNT_VERSION,
            "outcome": "listed",
            "accounts": [{
                "account_id": "account-work",
                "current": true,
                "usage": { "used_percent": 40, "window": "weekly" },
            }],
        });
        let framed = frame::encode(&older_desktop, MAX_SESSION_ACCOUNT_BYTES).expect("encode");
        let read_back = read(&mut framed.as_slice()).expect("an older desktop's answer reads");
        assert!(read_back.accounts[0].separate_limits.is_empty());

        let mut newer_desktop = serde_json::to_value(HubSessionAccountResult::answered(
            SessionAccountOutcome::Listed,
            choices(),
        ))
        .expect("to value");
        newer_desktop["accounts"][1]["a_field_from_a_later_desktop"] = serde_json::json!(true);
        let framed = frame::encode(&newer_desktop, MAX_SESSION_ACCOUNT_BYTES).expect("encode");
        assert_eq!(
            read(&mut framed.as_slice())
                .expect("unknown fields are ignored")
                .accounts,
            choices()
        );
    }

    /// Whether an agent ran on an account is the hosting backend's fact, so
    /// both answers cross as written, and an answer without it (an older
    /// desktop, an older backend, the default account) stays "not known"
    /// rather than reading as "no agent ran".
    #[test]
    fn agent_ran_crosses_only_as_the_desktop_said_it() {
        let value = serde_json::to_value(choices()).expect("to value");
        assert_eq!(value[1]["agent_ran"], serde_json::json!(true));
        assert_eq!(value[2]["agent_ran"], serde_json::json!(false));

        let older_desktop = serde_json::json!({
            "hub_session_account_version": HUB_SESSION_ACCOUNT_VERSION,
            "outcome": "listed",
            "accounts": [{ "account_id": "account-work", "current": true }],
        });
        let framed = frame::encode(&older_desktop, MAX_SESSION_ACCOUNT_BYTES).expect("encode");
        let read_back = read(&mut framed.as_slice()).expect("an older desktop's answer reads");
        assert_eq!(read_back.accounts[0].agent_ran, None);
    }

    #[test]
    fn an_odd_signed_out_value_is_ignored_without_failing_the_list() {
        let answer = serde_json::json!({
            "hub_session_account_version": HUB_SESSION_ACCOUNT_VERSION,
            "outcome": "listed",
            "accounts": [
                {
                    "account_id": "account-odd-type",
                    "label": "Odd",
                    "signed_out": "yes"
                },
                {
                    "account_id": "account-odd-fields",
                    "label": "Odd fields",
                    "signed_out": { "since_ms": "not-a-number", "last_seen": 42 }
                },
                {
                    "account_id": "account-zero-ts",
                    "label": "Zero",
                    "signed_out": { "since_ms": 0, "last_seen": "future_reason" }
                },
                {
                    "account_id": "account-good",
                    "label": "Good",
                    "current": true,
                    "signed_out": { "since_ms": 1_700_000_000_000_i64, "last_seen": "login_refused" }
                }
            ],
        });
        let framed = frame::encode(&answer, MAX_SESSION_ACCOUNT_BYTES).expect("encode");
        let read_back =
            read(&mut framed.as_slice()).expect("odd signed_out values never fail the list");
        assert_eq!(read_back.accounts.len(), 4);
        assert_eq!(read_back.accounts[0].signed_out, None);
        assert_eq!(
            read_back.accounts[1].signed_out,
            Some(AccountSignedOut {
                since_ms: None,
                last_seen: None,
            })
        );
        assert_eq!(
            read_back.accounts[2].signed_out,
            Some(AccountSignedOut {
                since_ms: None,
                last_seen: Some(AccountSignedOutObservation::Other),
            })
        );
        assert_eq!(
            read_back.accounts[3].signed_out,
            Some(AccountSignedOut {
                since_ms: Some(1_700_000_000_000),
                last_seen: Some(AccountSignedOutObservation::LoginRefused),
            })
        );
    }

    #[test]
    fn an_odd_login_expires_at_ms_value_is_ignored_without_failing_the_list() {
        let answer = serde_json::json!({
            "hub_session_account_version": HUB_SESSION_ACCOUNT_VERSION,
            "outcome": "listed",
            "accounts": [
                {
                    "account_id": "account-str",
                    "label": "Str",
                    "login_expires_at_ms": "2027-01-03"
                },
                {
                    "account_id": "account-zero",
                    "label": "Zero",
                    "login_expires_at_ms": 0
                },
                {
                    "account_id": "account-negative",
                    "label": "Neg",
                    "login_expires_at_ms": -5
                },
                {
                    "account_id": "account-good",
                    "label": "Good",
                    "current": true,
                    "login_expires_at_ms": 1_800_000_000_000_i64
                }
            ],
        });
        let framed = frame::encode(&answer, MAX_SESSION_ACCOUNT_BYTES).expect("encode");
        let read_back = read(&mut framed.as_slice())
            .expect("odd login_expires_at_ms values never fail the list");
        assert_eq!(read_back.accounts.len(), 4);
        assert_eq!(read_back.accounts[0].login_expires_at_ms, None);
        assert_eq!(read_back.accounts[1].login_expires_at_ms, None);
        assert_eq!(read_back.accounts[2].login_expires_at_ms, None);
        assert_eq!(
            read_back.accounts[3].login_expires_at_ms,
            Some(1_800_000_000_000)
        );
    }

    #[test]
    fn an_odd_outside_project_value_is_ignored_without_failing_the_list() {
        let answer = serde_json::json!({
            "hub_session_account_version": HUB_SESSION_ACCOUNT_VERSION,
            "outcome": "listed",
            "accounts": [
                {
                    "account_id": "account-obj",
                    "label": "Obj",
                    "outside_project": { "name": "Future shape" }
                },
                {
                    "account_id": "account-blank",
                    "label": "Blank",
                    "outside_project": "   "
                },
                {
                    "account_id": "account-num",
                    "label": "Num",
                    "outside_project": 42
                },
                {
                    "account_id": "account-good",
                    "label": "Good",
                    "outside_project": "  Client App  "
                }
            ],
        });
        let framed = frame::encode(&answer, MAX_SESSION_ACCOUNT_BYTES).expect("encode");
        let read_back =
            read(&mut framed.as_slice()).expect("odd outside_project values never fail the list");
        assert_eq!(read_back.accounts.len(), 4);
        assert_eq!(read_back.accounts[0].outside_project, None);
        assert_eq!(read_back.accounts[1].outside_project, None);
        assert_eq!(read_back.accounts[2].outside_project, None);
        assert_eq!(
            read_back.accounts[3].outside_project.as_deref(),
            Some("Client App")
        );
    }

    #[test]
    fn a_refusal_carries_a_code_the_screen_can_branch_on() {
        let framed = encode(&HubSessionAccountResult::refused(
            "Confirm the restart",
            "confirmation_required",
        ))
        .expect("encode");
        let read = read(&mut framed.as_slice()).expect("read");
        assert_eq!(read.outcome, SessionAccountOutcome::Refused);
        assert_eq!(read.code.as_deref(), Some("confirmation_required"));
        assert!(read.accounts.is_empty());
    }

    #[test]
    fn a_newer_document_is_refused_rather_than_guessed() {
        let framed = frame::encode(
            &serde_json::json!({ "hub_session_account_version": HUB_SESSION_ACCOUNT_VERSION + 1 }),
            MAX_SESSION_ACCOUNT_BYTES,
        )
        .expect("encode");
        assert!(matches!(
            read(&mut framed.as_slice()),
            Err(DocumentError::UnsupportedVersion { .. })
        ));
    }

    /// Nothing on the wire could carry a credential: only ids, labels,
    /// usage with the provider's names for its separate limits, and whether
    /// an agent ran. A field added later must fail here first.
    #[test]
    fn a_choice_has_no_field_that_could_carry_a_credential() {
        let value = serde_json::to_value(&choices()[1]).expect("to value");
        let mut fields: Vec<&str> = value
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        fields.sort_unstable();
        assert_eq!(
            fields,
            [
                "account_id",
                "agent_ran",
                "current",
                "label",
                "login_expires_at_ms",
                "pending",
                "separate_limits",
                "usage"
            ]
        );
        let mut limit_fields: Vec<&str> = value["separate_limits"][0]
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        limit_fields.sort_unstable();
        assert_eq!(
            limit_fields,
            ["name", "resets_in", "used_percent", "window"]
        );
    }

    #[test]
    fn many_accounts_still_fit_in_one_frame() {
        let accounts = (0..64)
            .map(|index| SessionAccountChoice {
                account_id: Some(format!("account-{index}-with-a-reasonably-long-identifier")),
                label: Some(format!(
                    "An account label that somebody typed at length {index}"
                )),
                current: index == 0,
                pending: false,
                usage: Some(AccountUsage {
                    used_percent: 50,
                    window: UsageWindow::FiveHour,
                    resets_in: Some("4h 59m".to_string()),
                }),
                separate_limits: (0..4)
                    .map(|model| SeparateLimitUsage {
                        name: Some(format!("A model with a long name {model}")),
                        used_percent: 100,
                        window: Some(UsageWindow::Weekly),
                        resets_in: Some("6d 23h".to_string()),
                    })
                    .collect(),
                agent_ran: Some(index % 2 == 0),
                // The mark costs bytes on every row at worst.
                unnamed: true,
                signed_out: (index % 4 == 0).then_some(AccountSignedOut {
                    since_ms: Some(1_700_000_000_000),
                    last_seen: Some(AccountSignedOutObservation::LoginRefused),
                }),
                login_expires_at_ms: (index % 4 != 0).then_some(1_800_000_000_000),
                outside_project: (index % 5 == 0).then(|| "Client Project".to_string()),
                outside_project_confirm: (index % 5 == 0).then(|| OutsideProjectConfirm {
                    agent_id: "agent-1".to_string(),
                    project_id: "project-1".to_string(),
                    project_name: "Client Project".to_string(),
                    set_tag: "v1:0123456789abcdef".to_string(),
                }),
            })
            .collect();
        let framed = encode(&HubSessionAccountResult::answered(
            SessionAccountOutcome::Listed,
            accounts,
        ))
        .expect("sixty-four accounts with four model limits each fit");
        assert_eq!(
            read(&mut framed.as_slice()).expect("read").accounts.len(),
            64
        );
    }

    #[test]
    fn malformed_outside_project_confirm_reads_as_absent_without_failing_the_list() {
        let framed = frame::encode(
            &serde_json::json!({
                "hub_session_account_version": HUB_SESSION_ACCOUNT_VERSION,
                "outcome": "listed",
                "accounts": [
                    { "account_id": "a", "outside_project": "P", "outside_project_confirm": "odd" },
                    { "account_id": "b", "outside_project": "P", "outside_project_confirm": { "agent_id": "a1", "project_id": "", "project_name": "P", "set_tag": "t" } },
                    { "account_id": "c", "outside_project": "P", "outside_project_confirm": { "agent_id": " a1 ", "project_id": "p1", "project_name": "P", "set_tag": "t1" } }
                ]
            }),
            MAX_SESSION_ACCOUNT_BYTES,
        )
        .expect("encode");
        let parsed = read(&mut framed.as_slice()).expect("read");
        assert_eq!(parsed.accounts[0].outside_project_confirm, None);
        assert_eq!(parsed.accounts[1].outside_project_confirm, None);
        assert_eq!(
            parsed.accounts[2].outside_project_confirm,
            Some(OutsideProjectConfirm {
                agent_id: "a1".to_string(),
                project_id: "p1".to_string(),
                project_name: "P".to_string(),
                set_tag: "t1".to_string(),
            })
        );
    }
}
