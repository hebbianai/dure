//! Whether a phone of a full Host's own hub may answer for the person (#3460).
//!
//! No app runs at such a hub. The person answers on the card in the main window
//! of the app on their computer, which signs the answer with a key of its own
//! and sends it over SSH. This hub pins the first key that tells it anything,
//! and goes by no other from then on. An answer holds for this hub alone, and
//! only when it is newer than the last one, or is that one sent again because its
//! reply was lost: that says nothing new.
//!
//! Where the system can't keep a key to one app, the computer keeps it in a file
//! only its account reads, and any program of that account could sign with it.
//!
//! No operation changes the pinned key. A person who moves to another computer
//! deletes [`FILE`] on the Host.

use super::home::HostedIdentity;
use super::storage_failure;
use crate::{BackendDispatchError, private_record, team};
use dure_phone_hub::signed_answers::signed_bytes;
use dure_team::identity::{PublicKey, Signature};
use serde::{Deserialize, Serialize};

const FILE: &str = "hub-answers-key.json";

/// Refused: it isn't signed by the key it names, or is no newer than the last.
const INVALID: &str = "phone_answers_not_signed";
/// Refused: this hub goes by another app: another computer's, or this one's
/// from before it lost its key.
const OTHER_APP: &str = "phone_answers_other_app";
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

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Pinned {
    key: PublicKey,
    /// When the last answer was signed, by that computer's clock.
    last_at_ms: u64,
    last_signature: Signature,
}

pub(super) fn follow(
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
    let signed = signed_bytes(&identity.server_id, device_id, *allow, *at_ms);
    if !team::holds(key, &signed, signature) {
        return Err(INVALID.into());
    }
    let path = identity.directory.join(FILE);
    // One that can't be read pins no key, so nothing may take its place.
    let pinned: Option<Pinned> = private_record::read(&path)
        .map_err(storage_failure)?
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()
        .map_err(|error| BackendDispatchError::from(error.to_string()))?;
    match pinned {
        Some(pinned) if pinned.key != *key => return Err(OTHER_APP.into()),
        Some(pinned) if pinned.last_signature == *signature => {}
        Some(pinned) if pinned.last_at_ms >= *at_ms => return Err(INVALID.into()),
        _ => {}
    }
    let registry = &identity.registry;
    let failed = |error: dure_phone_hub::identity::IdentityError| {
        BackendDispatchError::from(error.to_string())
    };
    let no_phone = || {
        BackendDispatchError::from(NO_PHONE).with_message("This phone is no longer paired there.")
    };
    let phones = registry.load().map_err(failed)?;
    if !phones
        .iter()
        .any(|phone| phone.device_id == *device_id && phone.has_connected())
    {
        return Err(no_phone());
    }
    // First, so that an answer that was followed never counts again.
    let pinned = Pinned {
        key: *key,
        last_at_ms: *at_ms,
        last_signature: *signature,
    };
    private_record::write(&path, &pinned).map_err(storage_failure)?;
    if registry.decide_answers(device_id, *allow).map_err(failed)? {
        Ok(())
    } else {
        Err(no_phone())
    }
}
