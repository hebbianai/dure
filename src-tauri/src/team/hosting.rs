// The team organizations this computer's backend hosts, as their owner on
// this device founds them (team contract D0, section 6). The hub founds one
// unsealed; this app keeps its record and keys, signs its seal at the
// system's prompt, and the hub seals it. A seal that does not land, or not
// in time, takes the organization back out with nothing of it left open.

use std::time::{Duration, Instant};

use dure_team::host::SEAL_WITHIN_MS;
use dure_team::id::{ClientId, DeviceId, DeviceKind, Handle, OrgId, PrincipalId};
use dure_team::identity::{MembershipLog, Seen};
use serde::Deserialize;
use serde_json::{json, Value};

use super::client::{ClientError, DeviceClient};
use super::join_record::Invites;
use super::keys::OrganizationKeys;
use super::management::{Management, SealedState};
use super::record::{Host, Joined, Kept, Progress};

/// The hub's team operations, which only the app's native side may ask. The
/// app asks them of its backend; a test, of a control plane it runs.
pub(crate) trait HostingHub {
    fn team_create(&self, request: &Value) -> Result<Value, HostingError>;
    fn team_seal(&self, request: &Value) -> Result<Value, HostingError>;
    fn team_delete(&self, organization: &OrgId) -> Result<(), HostingError>;
}

/// Why the hub did not do what it was asked.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HostingError {
    /// It could not be reached, or failed, with its code.
    Hub(String),
    /// It refused, with the core's refusal.
    Refused(Value),
}

/// What founding an organization needs from the person.
#[derive(Clone, Debug)]
pub(crate) struct Founding {
    /// What the organization is called.
    pub name: String,
    /// What its first owner, this device's person, is called there.
    pub display_name: String,
    pub device_kind: DeviceKind,
    /// Names the founding, so that asked again it is the same one.
    pub client_id: ClientId,
}

/// Why an organization was not founded. Nothing of it is left open.
#[derive(Debug)]
pub(crate) enum NotFounded {
    Hub(HostingError),
    /// Its seal was not signed, or not sent within the hub's window.
    Seal(ClientError),
    Late,
    /// This app could not keep its record or keys.
    Kept(ClientError),
    /// The hub's answer could not be read.
    Answer,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Created {
    organization_id: OrgId,
    principal: PrincipalId,
    device: DeviceId,
    handle: Handle,
    host: CreatedHost,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreatedHost {
    server_id: String,
    fingerprint: String,
    relay: String,
}

/// The hub's window for a seal after its founding.
pub(crate) fn seal_window() -> Duration {
    Duration::from_millis(u64::try_from(SEAL_WITHIN_MS).unwrap_or(0))
}

/// Founds an organization this computer's backend hosts, with this device's
/// person as its first owner: new keys, the hub's founding, this app's
/// record, the seal signed at the system's prompt, and the hub's seal, all
/// within `window` of the founding. When any step after the founding fails,
/// the organization is deleted again and this app forgets its record and
/// keys.
pub(crate) fn found(
    client: &DeviceClient,
    hub: &dyn HostingHub,
    founding: &Founding,
    window: Duration,
) -> Result<Kept, NotFounded> {
    let keys = client
        .organizations
        .new_keys()
        .map_err(|error| NotFounded::Kept(error.into()))?;
    let started = Instant::now();
    let created = hub.team_create(&json!({
        "schemaVersion": 1,
        "clientId": founding.client_id,
        "name": founding.name,
        "displayName": founding.display_name,
        "personKey": keys.person().to_string(),
        "deviceKey": keys.device().to_string(),
        "deviceKind": founding.device_kind,
        "keystoreClass": keys.class(),
    }));
    let created = match created.and_then(|answer| refused_or(answer)) {
        Ok(answer) => answer,
        Err(error) => {
            let _ = keys.forget();
            return Err(NotFounded::Hub(error));
        }
    };
    let Ok(created) = serde_json::from_value::<Created>(created) else {
        let _ = keys.forget();
        return Err(NotFounded::Answer);
    };
    let organization = created.organization_id.clone();
    let undo = |kept: Option<&Kept>, keys: OrganizationKeys| {
        let _ = hub.team_delete(&organization);
        match kept {
            Some(kept) => {
                let _ = client.organizations.forget(kept);
            }
            None => {
                let _ = keys.forget();
            }
        }
    };
    let joined = Joined {
        organization: created.organization_id,
        name: founding.name.clone(),
        host: Host {
            relay_endpoint: created.host.relay,
            server_id: created.host.server_id,
            fingerprint: created.host.fingerprint,
        },
        root_key: *keys.person(),
        principal: created.principal,
        device: created.device,
        person_key: *keys.person(),
        device_key: *keys.device(),
        keystore_class: keys.class(),
        invites: Invites::default(),
        progress: Progress::default(),
    };
    let kept = match client.organizations.add(joined) {
        Ok(kept) => kept,
        Err(error) => {
            undo(None, keys);
            return Err(NotFounded::Kept(error.into()));
        }
    };
    // The one judgment on no followed log: an organization not sealed yet has
    // none, and its seal is the log's first entry. It is judged against the
    // empty log that founds it, read by the key this app just made.
    let founding_log = MembershipLog::read_by(*keys.person(), Seen::default());
    let seal_id = founding.client_id.clone();
    let attested = client.approve(
        &kept,
        SealedState {
            name: &founding.name,
            log: &founding_log,
        },
        Management::Create {
            handle: created.handle,
            display_name: founding.display_name.clone(),
            device_kind: founding.device_kind.clone(),
        },
        &[],
        &seal_id,
    );
    let attested = match attested {
        Ok(attested) => attested,
        Err(error) => {
            undo(Some(&kept), keys);
            return Err(NotFounded::Seal(error));
        }
    };
    if started.elapsed() > window {
        undo(Some(&kept), keys);
        return Err(NotFounded::Late);
    }
    let Ok(command) = String::from_utf8(attested.frame.clone()) else {
        undo(Some(&kept), keys);
        return Err(NotFounded::Answer);
    };
    let sealed = hub.team_seal(&json!({
        "schemaVersion": 1,
        "organizationId": organization,
        "clientId": attested.client_id,
        "command": command,
        "attestation": attested.attestation,
    }));
    match sealed.and_then(|answer| refused_or(answer)) {
        Ok(_) => Ok(kept),
        Err(error) => {
            undo(Some(&kept), keys);
            Err(NotFounded::Hub(error))
        }
    }
}

/// The hub's answer, or its refusal when it gave one.
fn refused_or(answer: Value) -> Result<Value, HostingError> {
    match answer.get("refused") {
        Some(refusal) => Err(HostingError::Refused(refusal.clone())),
        None => Ok(answer),
    }
}

#[cfg(test)]
#[path = "hosting_tests.rs"]
mod tests;
