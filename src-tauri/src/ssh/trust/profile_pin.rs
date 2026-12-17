//! `dure profiles add` and `dure backend install` ask the app to pin a
//! backend profile's host keys (`/ssh/hosts/pin`, `profile_pins_v1`, #2232).
//!
//! The app writes the copy itself, under Dure's lock, from the keys it trusts
//! for the Host at that moment. A withdrawal takes the same lock, so a pin
//! and a withdrawal never overlap: a pin before a withdrawal is gone over by
//! it, and a pin after one no longer finds the key trusted.
//!
//! The request carries what the CLI verified the backend with: the
//! known_hosts name and the fingerprints, in order. The app only compares
//! them with what it reads under the lock, and refuses where they differ.
//! It never writes a key, a name or a path taken from a request. Asked again
//! with the same keys, it writes nothing, so a CLI that gave up waiting can
//! ask again.

use super::super::accepted::{is_sha256_fingerprint, writable_name, Said};
use super::{trusted_on_file, uncoded, KeyQuestion, Local};
use dure_backend_client::pinned_keys::pinned_copy;
use dure_backend_client::ssh_route::profile_known_hosts_name;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The most keys one Host's copy pins.
const MAX_KEYS: usize = 64;

/// What the CLI asks the app to pin.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PinRequest {
    profile_id: String,
    /// The known_hosts name the CLI filed the keys under when it verified
    /// the backend: the Host's saved address.
    name: String,
    /// The fingerprints of those keys, in the order they were filed.
    fingerprints: Vec<String>,
}

/// A key a pinned copy holds.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PinnedKey {
    key_type: String,
    fingerprint: String,
}

/// What became of a pin. A refusal leaves the copy as it was.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub(crate) enum PinAnswer {
    /// The copy holds these keys now; `changed` where it didn't before.
    Pinned {
        changed: bool,
        keys: Vec<PinnedKey>,
    },
    Refused {
        code: &'static str,
        message: String,
    },
}

/// The request is malformed.
const INVALID: &str = "invalid_request";
/// The Host is being removed.
const NOT_FOUND: &str = "ssh_host_not_found";
/// The keys trusted now, or the Host's address, aren't the ones sent.
const CHANGED: &str = "ssh_host_keys_changed";
/// The lock, the record, the list of withdrawn keys or the copy can't be
/// read or written.
const FAILED: &str = "ssh_profile_pin_failed";

fn refused(code: &'static str, message: impl Into<String>) -> PinAnswer {
    PinAnswer::Refused {
        code,
        message: message.into(),
    }
}

impl PinRequest {
    fn check(&self) -> Result<(), String> {
        if !dure_backend_client::valid_profile_id(&self.profile_id) {
            return Err("profileId must be a backend profile ID".into());
        }
        writable_name(&self.name)?;
        if self.fingerprints.is_empty()
            || self.fingerprints.len() > MAX_KEYS
            || !self
                .fingerprints
                .iter()
                .all(|fingerprint| is_sha256_fingerprint(fingerprint))
        {
            return Err(format!(
                "fingerprints must be 1 to {MAX_KEYS} SHA256 fingerprints as ssh-keygen -l prints them"
            ));
        }
        Ok(())
    }
}

impl Local {
    /// Pins the keys Dure trusts now for the registered Host `question`
    /// describes as `request`'s profile's copy, where they are the ones the
    /// request names.
    pub(crate) fn pin_profile(&self, question: &KeyQuestion, request: &PinRequest) -> PinAnswer {
        if let Err(why) = request.check() {
            return refused(INVALID, why);
        }
        let Some(host_id) = question.host_id.as_deref() else {
            return refused(INVALID, "a pin names the registered SSH Host it is for");
        };
        let Some(keys) = &self.dure_keys else {
            return refused(FAILED, "Dure's home can't be found, so nothing was pinned.");
        };
        // Where the Host's connections go, outside the lock: `ssh -G` may
        // take seconds.
        let endpoint = question.endpoint();
        let located = match self.locate(
            question.saved(&endpoint),
            question.ssh_config_alias.as_deref(),
        ) {
            Ok(located) => located,
            Err(failure) => return refused(CHANGED, uncoded(failure)),
        };
        self.retire_superseded(&located.known_host);
        let locked = match keys.lock() {
            Ok(locked) => locked,
            Err(failure) => return refused(FAILED, failure),
        };
        if locked.host_removed(host_id) {
            return refused(
                NOT_FOUND,
                "The SSH Host is being removed, so nothing was pinned.",
            );
        }
        let changed = || {
            refused(
                CHANGED,
                format!(
                    "The keys Dure trusts for {} changed since they were read, so nothing was pinned.",
                    question.name()
                ),
            )
        };
        let Ok(trusted) = trusted_on_file(&located) else {
            return changed();
        };
        let fingerprints: Vec<String> = trusted.iter().map(|key| key.fingerprint.clone()).collect();
        let name = profile_known_hosts_name(&question.host, question.port);
        if trusted.is_empty() || request.name != name || request.fingerprints != fingerprints {
            return changed();
        }
        // Never pinned without a record of them, as nothing prints a key
        // without one.
        let kept = locked.record().and_then(|mut record| {
            locked.keep(
                &mut record,
                &located.known_host.entry,
                Said::Trusted(&fingerprints),
            )
        });
        if let Err(failure) = kept {
            return refused(FAILED, failure);
        }
        let copy = pinned_copy(
            &name,
            trusted
                .iter()
                .map(|key| (key.key_type.as_str(), key.blob.as_str())),
        );
        let pinned = BTreeSet::from_iter(fingerprints);
        match locked.pin_profile(&request.profile_id, copy.as_bytes(), &pinned) {
            Ok(changed) => PinAnswer::Pinned {
                changed,
                keys: trusted
                    .into_iter()
                    .map(|key| PinnedKey {
                        key_type: key.key_type,
                        fingerprint: key.fingerprint,
                    })
                    .collect(),
            },
            Err(failure) => refused(FAILED, failure),
        }
    }
}

/// Pins a backend profile's host keys, for `dure profiles add` and
/// `dure backend install` (#2232).
#[tauri::command]
pub(crate) async fn ssh_profile_pin(
    question: KeyQuestion,
    request: PinRequest,
) -> Result<PinAnswer, String> {
    tauri::async_runtime::spawn_blocking(move || Local::of_user().pin_profile(&question, &request))
        .await
        .map_err(|error| format!("ssh_profile_pin_task_failed: {error}"))
}
