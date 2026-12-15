//! A server key that waits on a person, shown on their own paired phone, and
//! the phone's answer (#1787).
//!
//! # Who decides what
//!
//! The desktop app keeps the asks (`<Dure home>/ssh/key-asks.json`) and is the
//! only writer of an accepted key. It builds each [`HubSshKeyAsk`] from its own
//! files; the main window adds only the Host's label and the asking Agent's
//! name. The hub serves the asks in its catalog and carries a phone's
//! [`SshKeyAnswer`] to the app, which checks it against the current ask before
//! anything else.
//!
//! # Why `since` names the ask
//!
//! `key-asks.json` v1 refuses fields it doesn't know, so it can't gain an ID
//! while an older app channel reads the same Dure home. An ask's `since`
//! changes when it is declined, asked again or shows another key, so the four
//! of `host_id`, `name`, `fingerprint` and `since` name one ask, and any change
//! answers [`SshKeyAnswerOutcome::Stale`].
//!
//! # Compatibility
//!
//! Additive: the catalog's `ssh_key_asks` and `ssh_key_answer` are skipped
//! when empty, so an older phone never sees them, and an older hub reads
//! `ssh_key_answer_v1` as `HubRequest::Unsupported`. The phone sends an answer
//! only where the catalog says `ssh_key_answer`.

use crate::frame::{self, FrameError, MAX_HELLO_BYTES};
use serde::{Deserialize, Serialize};
use std::io::Read;

/// The version of [`HubSshKeyAnswerResult`] this build speaks.
pub const HUB_SSH_KEY_ANSWER_VERSION: u16 = 1;

/// The most asks a catalog carries, newest first.
pub const MAX_SSH_KEY_ASKS: usize = 16;

/// The longest Host label or Agent name a catalog carries, in code points.
pub const MAX_SSH_KEY_ASK_LABEL_CODE_POINTS: usize = 128;

/// One waiting key, as the phone shows it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubSshKeyAsk {
    /// The registered Host's ID in the desktop app.
    pub host_id: String,
    /// The person's label for the Host. None when it has none the phone can
    /// show as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_label: Option<String>,
    /// The known_hosts name the key would be filed under, such as
    /// `[db.example]:2222`: the address Dure dials, or the Host's
    /// `HostKeyAlias`.
    pub name: String,
    pub key_type: String,
    /// `SHA256:` and the key's digest, as Dure encodes it.
    pub fingerprint: String,
    /// When the key was read, declined or asked again, as
    /// `YYYY-MM-DDTHH:MM:SSZ`. With the three above it names the ask.
    pub since: String,
    /// The Agent that asked, from the app's own record. Display only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    /// Whether the phone may accept it: no earlier key under the name, no
    /// fingerprint given that didn't match, and no key it would replace. The
    /// desktop card asks twice about the others, so the phone sends them to
    /// the computer. The app checks this again when it is answered.
    pub plain: bool,
}

/// A phone's answer to one ask, as `HubRequest::SshKeyAnswerV1` carries it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SshKeyAnswer {
    pub host_id: String,
    pub name: String,
    pub fingerprint: String,
    pub since: String,
    /// Accept, or decline.
    pub accept: bool,
}

/// What became of an answer. The phone words each one itself; an outcome a
/// newer app adds reads as [`SshKeyAnswerOutcome::Unknown`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SshKeyAnswerOutcome {
    /// Dure trusts the key now.
    Accepted,
    /// Dure trusted the key already, and the ask is settled.
    AlreadyTrusted,
    /// The decline holds for the key until the person asks again on the
    /// Host's row.
    Declined,
    /// The ask changed or is gone: read the catalog again.
    Stale,
    /// The phone may not accept this ask: it isn't plain, or the app has
    /// not shown its Host since it started. The person accepts it on the
    /// computer.
    CheckOnComputer,
    /// The key no longer reads as unknown where the Host looks it up, or the
    /// Host leads elsewhere now. `advice` says what to do.
    NotUnknown,
    /// Nothing was trusted. `advice` says why.
    Refused,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct HubSshKeyAnswerResult {
    pub hub_ssh_key_answer_version: u16,
    pub outcome: SshKeyAnswerOutcome,
    /// The app's sentence for a person, with `NotUnknown` and `Refused`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advice: Option<String>,
}

impl HubSshKeyAnswerResult {
    #[must_use]
    pub fn new(outcome: SshKeyAnswerOutcome) -> Self {
        Self {
            hub_ssh_key_answer_version: HUB_SSH_KEY_ANSWER_VERSION,
            outcome,
            advice: None,
        }
    }

    #[must_use]
    pub fn with_advice(outcome: SshKeyAnswerOutcome, advice: impl Into<String>) -> Self {
        Self {
            advice: Some(advice.into()),
            ..Self::new(outcome)
        }
    }
}

/// Why an answer's result was not read.
#[derive(Debug)]
pub enum SshKeyAnswerError {
    Frame(FrameError),
    /// A version this build doesn't speak.
    Version(u16),
}

impl From<FrameError> for SshKeyAnswerError {
    fn from(error: FrameError) -> Self {
        Self::Frame(error)
    }
}

/// Hub side: one result as a frame.
///
/// # Errors
/// When serialization fails or the result exceeds the frame limit.
pub fn encode(result: &HubSshKeyAnswerResult) -> Result<Vec<u8>, FrameError> {
    // An outcome and one sentence: the greeting's limit is plenty.
    frame::encode(result, MAX_HELLO_BYTES)
}

/// Phone side: read the result. A version this build doesn't speak is
/// refused.
///
/// # Errors
/// When the frame is broken, the version differs or the document is
/// unreadable.
pub fn read<R: Read>(reader: &mut R) -> Result<HubSshKeyAnswerResult, SshKeyAnswerError> {
    #[derive(Deserialize)]
    struct Versioned {
        hub_ssh_key_answer_version: u16,
    }
    let payload = frame::read_bytes(reader, MAX_HELLO_BYTES)?;
    let malformed = |_| SshKeyAnswerError::Frame(FrameError::Malformed("not a key answer"));
    let versioned: Versioned = serde_json::from_slice(&payload).map_err(malformed)?;
    if versioned.hub_ssh_key_answer_version != HUB_SSH_KEY_ANSWER_VERSION {
        return Err(SshKeyAnswerError::Version(
            versioned.hub_ssh_key_answer_version,
        ));
    }
    serde_json::from_slice(&payload).map_err(malformed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::HubCatalog;
    use crate::hello::HubRequest;
    use serde_json::{Value, json};

    fn vector() -> Value {
        serde_json::from_str(include_str!("../testdata/ssh-key-ask-v1.json")).unwrap()
    }

    /// The shared vector's served asks, request and results read as this
    /// crate reads them, and write back the same.
    #[test]
    fn the_wire_is_the_shared_vector() {
        let vector = vector();
        let catalog: HubCatalog = serde_json::from_value(vector["catalog"].clone()).unwrap();
        assert_eq!(catalog.ssh_key_asks.len(), 2);
        assert!(catalog.ssh_key_answer);
        assert_eq!(serde_json::to_value(&catalog).unwrap(), vector["catalog"]);

        let request: HubRequest = serde_json::from_value(vector["request"].clone()).unwrap();
        let HubRequest::SshKeyAnswerV1 { answer } = &request else {
            panic!("{request:?}");
        };
        assert_eq!(answer.host_id, catalog.ssh_key_asks[0].host_id);
        assert_eq!(answer.since, catalog.ssh_key_asks[0].since);
        assert_eq!(serde_json::to_value(&request).unwrap(), vector["request"]);

        for result in vector["results"].as_array().unwrap() {
            let read: HubSshKeyAnswerResult = serde_json::from_value(result.clone()).unwrap();
            assert_ne!(read.outcome, SshKeyAnswerOutcome::Unknown, "{result}");
            assert_eq!(&serde_json::to_value(&read).unwrap(), result);
        }
    }

    /// An older phone's catalog has neither field; one without asks writes
    /// neither.
    #[test]
    fn a_catalog_without_asks_says_nothing_of_them() {
        let mut catalog: HubCatalog = serde_json::from_value(vector()["catalog"].clone()).unwrap();
        catalog.ssh_key_asks.clear();
        catalog.ssh_key_answer = false;
        let written = serde_json::to_value(&catalog).unwrap();
        assert!(written.get("ssh_key_asks").is_none(), "{written}");
        assert!(written.get("ssh_key_answer").is_none(), "{written}");
        let older: HubCatalog = serde_json::from_value(json!({
            "hub_catalog_version": crate::catalog::HUB_CATALOG_VERSION,
            "sessions": [],
            "unreachable": [],
        }))
        .unwrap();
        assert!(older.ssh_key_asks.is_empty() && !older.ssh_key_answer);
    }

    /// What an older peer does with the new wire, read through stand-ins that
    /// have the older types' serde attributes and none of the new names: an
    /// older hub reads the answer as a question it doesn't know, and an older
    /// phone reads the catalog without the asks.
    #[test]
    fn an_older_peer_reads_the_new_wire_as_unknown() {
        #[derive(Debug, Deserialize, PartialEq)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum OlderRequest {
            Catalog,
            #[serde(other)]
            Unsupported,
        }
        #[derive(Deserialize)]
        struct OlderCatalog {
            hub_catalog_version: u16,
            sessions: Vec<Value>,
        }
        let vector = vector();
        let older: OlderRequest = serde_json::from_value(vector["request"].clone()).unwrap();
        assert_eq!(older, OlderRequest::Unsupported);
        let older: OlderCatalog = serde_json::from_value(vector["catalog"].clone()).unwrap();
        assert_eq!(
            older.hub_catalog_version,
            crate::catalog::HUB_CATALOG_VERSION
        );
        assert!(older.sessions.is_empty());
    }

    /// A result round trips as a frame; an outcome a newer app adds reads as
    /// unknown, and another version is refused.
    #[test]
    fn a_result_round_trips_and_another_version_is_refused() {
        let result = HubSshKeyAnswerResult::with_advice(SshKeyAnswerOutcome::Refused, "no");
        let framed = encode(&result).unwrap();
        assert_eq!(read(&mut framed.as_slice()).unwrap(), result);

        let later = json!({ "hub_ssh_key_answer_version": 1, "outcome": "later_outcome" });
        let read_later: HubSshKeyAnswerResult = serde_json::from_value(later).unwrap();
        assert_eq!(read_later.outcome, SshKeyAnswerOutcome::Unknown);

        let other = json!({ "hub_ssh_key_answer_version": 2, "outcome": "accepted" });
        let framed = frame::encode(&other, MAX_HELLO_BYTES).unwrap();
        assert!(matches!(
            read(&mut framed.as_slice()),
            Err(SshKeyAnswerError::Version(2))
        ));
    }
}
