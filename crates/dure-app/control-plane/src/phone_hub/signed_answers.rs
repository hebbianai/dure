//! Whether a phone of a full Host's own hub may answer for the person (#3460).
//!
//! No app runs at such a hub. The person answers on the card in the main window
//! of the app on their computer, which signs the answer with a key of its own
//! and sends it over SSH. This hub goes by the one key in [`KEY_FILE`], in the
//! Dure home. The app puts it there itself, over SSH
//! (`src-tauri/src/hub/host_key.rs`): no operation of this backend does, and
//! without one no answer counts.
//!
//! An answer holds for this hub alone, and only when it is newer than the last
//! one, or is that one sent again because its reply was lost: that says nothing
//! new.

use super::home::HostedIdentity;
use super::storage_failure;
use crate::{BackendDispatchError, now_ms, private_record, team};
use dure_phone_hub::signed_answers::{KEY_FILE, KeyFile, signed_bytes};
use dure_team::identity::{PublicKey, Signature};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SIGNED_APP_LIFETIME: Duration = Duration::from_secs(5 * 60);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SignedAppProof {
    pub(crate) at_ms: u64,
    pub(crate) key: PublicKey,
    pub(crate) signature: Signature,
}

pub(crate) struct SignedAppCodes {
    pub(crate) last_file: &'static str,
    pub(crate) no_key: &'static str,
    pub(crate) other_app: &'static str,
    pub(crate) not_signed: &'static str,
    pub(crate) expired: &'static str,
    pub(crate) used: &'static str,
    pub(crate) terminal: bool,
}

pub(crate) struct FreshSignedApp {
    path: PathBuf,
    last: BTreeMap<String, u64>,
}

/// Verifies a 5-minute, monotonic-timestamp request signed by the app key in
/// `hub-answers-key.json`. Caller holds `state.folder_questions.signed`.
pub(crate) fn verify_signed_app(
    home: &Path,
    signed: &SignedAppProof,
    bytes: &[u8],
    codes: &SignedAppCodes,
    on_storage: fn(String) -> BackendDispatchError,
) -> Result<FreshSignedApp, BackendDispatchError> {
    let refuse = |code: &str, msg: &str| {
        if codes.terminal {
            BackendDispatchError::terminal(code).with_message(msg)
        } else {
            BackendDispatchError::from(code).with_message(msg)
        }
    };
    match goes_by(home, &signed.key) {
        GoesBy::ThisApp => {}
        GoesBy::OtherApp => {
            return Err(refuse(
                codes.other_app,
                "This server goes by another Dure app.",
            ));
        }
        GoesBy::Nobody => {
            return Err(refuse(
                codes.no_key,
                "No Dure app put its key on this server yet.",
            ));
        }
    }
    if !team::holds(&signed.key, bytes, &signed.signature) {
        return Err(if codes.terminal {
            BackendDispatchError::terminal(codes.not_signed)
        } else {
            codes.not_signed.into()
        });
    }
    let now = now_ms().map_err(|e| on_storage(e.to_string()))?;
    if u128::from(u64::try_from(now).unwrap_or(0).abs_diff(signed.at_ms))
        > SIGNED_APP_LIFETIME.as_millis()
    {
        return Err(refuse(
            codes.expired,
            "The signed request took too long to arrive, or the clocks differ by more than 5 minutes.",
        ));
    }
    let path = home.join(codes.last_file);
    let last: BTreeMap<String, u64> = private_record::read(&path)
        .map_err(|e| on_storage(e.to_string()))?
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()
        .map_err(|e| on_storage(e.to_string()))?
        .unwrap_or_default();
    if last
        .get(&signed.key.to_string())
        .is_some_and(|last| *last >= signed.at_ms)
    {
        return Err(refuse(
            codes.used,
            "This server already took this signed request or a later one.",
        ));
    }
    Ok(FreshSignedApp { path, last })
}

impl FreshSignedApp {
    pub(crate) fn count(
        mut self,
        signed: &SignedAppProof,
        on_storage: fn(String) -> BackendDispatchError,
    ) -> Result<(), BackendDispatchError> {
        self.last.insert(signed.key.to_string(), signed.at_ms);
        private_record::write(&self.path, &self.last).map_err(|e| on_storage(e.to_string()))
    }
}

/// The last answer, in the hub's home.
const LAST_FILE: &str = "hub-answers-last.json";

/// Refused: it isn't signed by the key it names.
const INVALID: &str = "phone_answers_not_signed";
/// Refused: no app put its key here.
const NO_KEY: &str = "phone_answers_no_key";
/// Refused: this hub goes by another app: another computer's, or this one's
/// from before it lost its key.
const OTHER_APP: &str = "phone_answers_other_app";
/// Refused: it is older than the last answer.
const OLDER: &str = "phone_answers_clock_behind";
/// Refused: no phone has connected as that device, or it was removed.
const NO_PHONE: &str = "phone_answers_phone_unknown";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SignedAnswer {
    pub(super) schema_version: u16,
    device_id: String,
    allow: bool,
    at_ms: u64,
    key: PublicKey,
    signature: Signature,
}

/// The last answer of each app this hub went by, by its key: the clock of one
/// says nothing about another's, and one that is put back repeats nothing.
type LastByKey = BTreeMap<String, Last>;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Last {
    /// When it was signed, by the clock of the computer that did.
    at_ms: u64,
    signature: Signature,
}

/// Whose answers this server takes, as the app with `key` sees it.
pub(crate) enum GoesBy {
    ThisApp,
    OtherApp,
    Nobody,
}

pub(crate) fn goes_by(dure_home: &Path, key: &PublicKey) -> GoesBy {
    let pinned = match private_record::read(&dure_home.join(KEY_FILE)) {
        Ok(None) => return GoesBy::Nobody,
        Ok(pinned) => pinned,
        Err(_) => None,
    };
    // One that can't be read, or that others may write, is not this app's
    // either, which can replace it.
    let pinned = pinned
        .and_then(|bytes| serde_json::from_slice::<KeyFile>(&bytes).ok())
        .and_then(|file| PublicKey::parse(&file.key).ok());
    if pinned == Some(*key) {
        GoesBy::ThisApp
    } else {
        GoesBy::OtherApp
    }
}

pub(super) fn follow(
    dure_home: &Path,
    identity: &HostedIdentity,
    answer: &SignedAnswer,
) -> Result<(), BackendDispatchError> {
    let SignedAnswer {
        device_id,
        allow,
        at_ms,
        key,
        signature,
        ..
    } = answer;
    let refused =
        |code: &str, message: &str| BackendDispatchError::from(code).with_message(message);
    match goes_by(dure_home, key) {
        GoesBy::ThisApp => {}
        GoesBy::OtherApp => {
            return Err(refused(OTHER_APP, "This server goes by another Dure app."));
        }
        GoesBy::Nobody => {
            return Err(refused(
                NO_KEY,
                "No Dure app put its key on this server yet.",
            ));
        }
    }
    let signed = signed_bytes(&identity.server_id, device_id, *allow, *at_ms);
    if !team::holds(key, &signed, signature) {
        return Err(INVALID.into());
    }
    let path = identity.directory.join(LAST_FILE);
    let mut last: LastByKey = private_record::read(&path)
        .map_err(storage_failure)?
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()
        .map_err(|error| BackendDispatchError::from(error.to_string()))?
        .unwrap_or_default();
    let mine = key.to_string();
    if last
        .get(&mine)
        .is_some_and(|last| last.at_ms >= *at_ms && last.signature != *signature)
    {
        return Err(refused(
            OLDER,
            "This computer's clock is behind the last answer this server took.",
        ));
    }
    let registry = &identity.registry;
    let failed = |error: dure_phone_hub::identity::IdentityError| {
        BackendDispatchError::from(error.to_string())
    };
    let no_phone = || refused(NO_PHONE, "This phone is no longer paired there.");
    let phones = registry.load().map_err(failed)?;
    if !phones
        .iter()
        .any(|phone| phone.device_id == *device_id && phone.has_connected())
    {
        return Err(no_phone());
    }
    // First, so that an answer that was followed never counts again.
    last.insert(
        mine,
        Last {
            at_ms: *at_ms,
            signature: *signature,
        },
    );
    private_record::write(&path, &last).map_err(storage_failure)?;
    if registry.decide_answers(device_id, *allow).map_err(failed)? {
        Ok(())
    } else {
        Err(no_phone())
    }
}
