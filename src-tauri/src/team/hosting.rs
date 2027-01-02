// The team organizations this computer's backend hosts, as their owner on
// this device founds them (team contract D0, section 6). The hub founds one
// unsealed; this app keeps its record and keys, signs its seal at the
// system's prompt, and the hub seals it. A founding that does not end
// sealed is taken back out, here and at the hub; one a stop cut short is
// finished or undone later, by the note it keeps from before the hub is
// asked (`settle_foundings`), at the hub it was founded at only: every
// channel's app keeps its records in one place, and each has its own hub.

use std::time::{Duration, Instant};

use dure_team::host::SEAL_WITHIN_MS;
use dure_team::id::{ClientId, DeviceId, DeviceKind, Handle, KeystoreClass, OrgId, PrincipalId};
use dure_team::identity::{MembershipLog, PublicKey, Seen};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::client::{ClientError, DeviceClient};
use super::join_record::Invites;
use super::management::{Management, SealedState};
use super::record::{Host, Joined, Kept, Note, NoteHold, Organizations, Progress, RecordError};

/// The hub's team operations, which only the app's native side may ask. The
/// app asks them of its backend; a test, of a hub it scripts.
pub(crate) trait HostingHub {
    /// The hub's certificate fingerprint, which the organizations it hosts
    /// name it by, from its own status.
    fn fingerprint(&self) -> Result<String, HostingError>;
    fn team_create(&self, request: &Value) -> Result<Value, HostingError>;
    fn team_seal(&self, request: &Value) -> Result<Value, HostingError>;
    fn team_delete(&self, organization: &OrgId) -> Result<(), HostingError>;
    fn team_list(&self) -> Result<Vec<Value>, HostingError>;
}

/// Why the hub did not do what it was asked.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HostingError {
    /// It could not be reached, or failed, with its code.
    Hub(String),
    /// It refused, with the core's refusal.
    Refused(Value),
}

/// The hub's code for an organization it does not host.
const UNKNOWN: &str = "team_organization_unknown";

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

/// Why an organization was not founded. What it began is taken back out,
/// or left to `settle_foundings` by its note where that could not finish.
#[derive(Debug)]
pub(crate) enum NotFounded {
    Hub(HostingError),
    /// Its seal was not signed.
    Seal(ClientError),
    /// Its seal was not signed within the hub's window.
    Late,
    /// This app could not keep its note, record or keys.
    Kept,
    /// The seal went unanswered and the hub can't say yet whether it took
    /// it: kept noted, and settled once it can. Founding again may make a
    /// second one.
    Unsettled,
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

/// What a founding this device began leaves to finish or undo: kept as a
/// note before the hub is asked, with the organization's id once the hub
/// names it, and dropped once it is sealed or undone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FoundingNote {
    /// The fingerprint of the hub it was founded at, as the hub's status
    /// said before the founding: only that hub settles it.
    hub: String,
    client_id: ClientId,
    keystore_class: KeystoreClass,
    person_key: PublicKey,
    device_key: PublicKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    organization: Option<OrgId>,
}

/// A founding under way, with its note, held by its keys for as long as it
/// runs: no settling, in this process or another over the same records,
/// meets it or any copy of its note.
struct Begun<'a> {
    client: &'a DeviceClient,
    hub: &'a dyn HostingHub,
    id: String,
    note: FoundingNote,
    _held: NoteHold,
}

impl Begun<'_> {
    fn keep(&self) -> Result<(), RecordError> {
        let body =
            serde_json::to_vec(&self.note).map_err(|error| RecordError::Io(error.to_string()))?;
        self.client
            .organizations
            .note(Note::Founding, &self.id, &body)
    }

    /// It ended sealed: nothing is left to finish.
    fn finished(&self) {
        let _ = self.client.organizations.unnote(Note::Founding, &self.id);
    }

    /// Takes it back out, at the hub it asked. Its note stays unless that
    /// went all the way.
    fn undo(&self) {
        if undo_founding(self.client, self.hub, &self.note, &self.note.hub) {
            let _ = self.client.organizations.unnote(Note::Founding, &self.id);
        }
    }
}

/// The hub's window for a seal after its founding.
pub(crate) fn seal_window() -> Duration {
    Duration::from_millis(u64::try_from(SEAL_WITHIN_MS).unwrap_or(0))
}

/// Founds an organization this computer's backend hosts, with this device's
/// person as its first owner: new keys, a note of the founding, the hub's
/// founding, this app's record, the seal signed at the system's prompt, and
/// the hub's seal, all within `window` of the founding. When it does not
/// end sealed, the organization is deleted at the hub and this app forgets
/// its record and keys; what could not be undone stays noted for
/// `settle_foundings` at the same hub.
pub(crate) fn found(
    client: &DeviceClient,
    hub: &dyn HostingHub,
    founding: &Founding,
    window: Duration,
) -> Result<Kept, NotFounded> {
    // Which hub this is, before anything is founded at it.
    let here = hub.fingerprint().map_err(NotFounded::Hub)?;
    let keys = client
        .organizations
        .new_keys()
        .map_err(|_| NotFounded::Kept)?;
    let started = Instant::now();
    let held = Organizations::new_note_id().ok().and_then(|id| {
        Some((
            client
                .organizations
                .hold_note(Note::Founding, &[*keys.person(), *keys.device()])?,
            id,
        ))
    });
    let Some((held, id)) = held else {
        let _ = keys.forget();
        return Err(NotFounded::Kept);
    };
    let mut begun = Begun {
        client,
        hub,
        id,
        _held: held,
        note: FoundingNote {
            hub: here,
            client_id: founding.client_id.clone(),
            keystore_class: keys.class(),
            person_key: *keys.person(),
            device_key: *keys.device(),
            organization: None,
        },
    };
    if begun.keep().is_err() {
        let _ = keys.forget();
        return Err(NotFounded::Kept);
    }
    let mut request = json!({
        "schemaVersion": 1,
        "clientId": founding.client_id,
        "name": founding.name,
        "displayName": founding.display_name,
        "personKey": keys.person().to_string(),
        "deviceKey": keys.device().to_string(),
        "deviceKind": founding.device_kind,
        "keystoreClass": keys.class(),
    });
    // An older hub must not found this workspace among the trial's.
    if client.organizations.keystore().protected() {
        request["protected"] = json!(true);
    }
    let created = hub.team_create(&request);
    // Refused, nothing was founded. Unanswered, the hub may have founded one
    // this app never learns the id of: it deletes an unsealed organization
    // once its window passes. Either way only the keys are this app's to drop.
    let answer = match created.and_then(refused_or) {
        Ok(answer) => answer,
        Err(error) => {
            begun.undo();
            return Err(NotFounded::Hub(error));
        }
    };
    // The organization's id first, so that whatever fails next takes it out.
    let organization = answer
        .get("organizationId")
        .and_then(Value::as_str)
        .and_then(|id| OrgId::new(id).ok());
    let Some(organization) = organization else {
        begun.undo();
        return Err(NotFounded::Answer);
    };
    begun.note.organization = Some(organization.clone());
    if begun.keep().is_err() {
        begun.undo();
        return Err(NotFounded::Kept);
    }
    // Founded at the hub asked, or not this founding's to keep.
    let created = match serde_json::from_value::<Created>(answer) {
        Ok(created)
            if created.organization_id == organization
                && created.host.fingerprint == begun.note.hub =>
        {
            created
        }
        _ => {
            begun.undo();
            return Err(NotFounded::Answer);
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
    let Ok(kept) = client.organizations.add(joined) else {
        begun.undo();
        return Err(NotFounded::Kept);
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
            begun.undo();
            return Err(NotFounded::Seal(error));
        }
    };
    if started.elapsed() > window {
        begun.undo();
        return Err(NotFounded::Late);
    }
    let Ok(command) = String::from_utf8(attested.frame.clone()) else {
        begun.undo();
        return Err(NotFounded::Answer);
    };
    let sealed = hub.team_seal(&json!({
        "schemaVersion": 1,
        "organizationId": organization,
        "clientId": attested.client_id,
        "command": command,
        "attestation": attested.attestation,
    }));
    match sealed.and_then(refused_or) {
        Ok(answer) if answer["reply"]["reply"] == "done" => {
            begun.finished();
            Ok(kept)
        }
        Ok(_) => {
            begun.undo();
            Err(NotFounded::Answer)
        }
        Err(error @ HostingError::Refused(_)) => {
            begun.undo();
            Err(NotFounded::Hub(error))
        }
        // Unanswered, it may be sealed: the hub's list says. Where that can't
        // be told now, the note stays for a later settling.
        Err(error) => match listed_state(hub, &organization) {
            Listed::Sealed => {
                begun.finished();
                Ok(kept)
            }
            Listed::NotSealed => {
                begun.undo();
                Err(NotFounded::Hub(error))
            }
            Listed::Unknown => Err(NotFounded::Unsettled),
        },
    }
}

/// Finishes or undoes what a founding this device began and did not end
/// left noted, as the hub says it stands: sealed, its note goes; not sealed,
/// or gone from the hub, it is taken back out; not known (the hub can't be
/// reached, or can't open it, or says what this build does not know), it
/// stays noted. A note without the organization's id leaves only its keys.
/// Only notes of foundings at this hub are settled; another hub's, as
/// another channel's app founds there, stay for it. A founding still
/// running, here or in another process, is its own to finish: it holds its
/// keys, and every note naming them is left.
pub(crate) fn settle_foundings(client: &DeviceClient, hub: &dyn HostingHub) {
    let notes = client.organizations.notes(Note::Founding);
    if notes.is_empty() {
        return;
    }
    // Not known which hub this is: nothing is settled at it.
    let Ok(here) = hub.fingerprint() else {
        return;
    };
    for (id, body) in notes {
        // One this build can't read acts on nothing, and stays: another
        // channel's build, older or newer, may have written it.
        let Ok(note) = serde_json::from_slice::<FoundingNote>(&body) else {
            continue;
        };
        if note.hub != here {
            continue;
        }
        let Some(_held) = client
            .organizations
            .hold_note(Note::Founding, &[note.person_key, note.device_key])
        else {
            continue;
        };
        // As it is now that its founding is held: it may have ended.
        let now = client
            .organizations
            .notes(Note::Founding)
            .into_iter()
            .find(|(noted, _)| noted == &id)
            .and_then(|(_, body)| serde_json::from_slice::<FoundingNote>(&body).ok());
        let Some(note) = now.filter(|now| {
            now.person_key == note.person_key
                && now.device_key == note.device_key
                && now.hub == here
        }) else {
            continue;
        };
        let settled = match &note.organization {
            None => undo_founding(client, hub, &note, &here),
            // As the hub lists it now that its founding is held: a list read
            // for an earlier note may show it before a founding that ran
            // meanwhile sealed it.
            Some(organization) => match listed_state(hub, organization) {
                Listed::Sealed => true,
                Listed::NotSealed => undo_founding(client, hub, &note, &here),
                Listed::Unknown => false,
            },
        };
        if settled {
            let _ = client.organizations.unnote(Note::Founding, &id);
        }
    }
}

/// How the hub lists an organization.
#[derive(Debug, PartialEq)]
enum Listed {
    Sealed,
    /// Being founded still, or gone.
    NotSealed,
    /// The hub can't be reached, or can't open it, or lists it in a way
    /// this build does not know: a newer hub's state is no reason to undo.
    Unknown,
}

fn listed_state(hub: &dyn HostingHub, organization: &OrgId) -> Listed {
    hub.team_list()
        .map_or(Listed::Unknown, |listed| state_in(&listed, organization))
}

fn state_in(listed: &[Value], organization: &OrgId) -> Listed {
    let entry = listed
        .iter()
        .find(|entry| entry["organizationId"] == organization.as_str());
    let Some(entry) = entry else {
        return Listed::NotSealed;
    };
    match entry["state"].as_str() {
        Some("active" | "frozen") => Listed::Sealed,
        Some("unsealed") => Listed::NotSealed,
        _ => Listed::Unknown,
    }
}

/// Takes a founding back out at `hub`, whose fingerprint is `here`: the
/// organization at the hub, then this app's record of it, else the keys it
/// made. Only a founding at this hub, and only what the sealed records and
/// the keystore show was this device's founding there, is touched, the
/// hub's organization included: a note is not sealed, and one another
/// program wrote undoes nothing. True once nothing of it is left to undo.
fn undo_founding(
    client: &DeviceClient,
    hub: &dyn HostingHub,
    note: &FoundingNote,
    here: &str,
) -> bool {
    // Another hub's organization is no more this one's to delete than its
    // record is to forget here.
    if note.hub != here {
        return false;
    }
    // This founding's record: one this device founded, with the note's keys.
    // Where the organization's record is not this founding's (joined, or
    // with other keys), the organization is not its to delete: only keys of
    // its own, named by no record, may go.
    let mut its_organization = true;
    let record = match note
        .organization
        .as_ref()
        .map(|organization| client.organizations.find(organization))
    {
        Some(Ok(Some(kept))) => {
            let joined = kept.joined();
            if !joined.founded_here()
                || joined.person_key != note.person_key
                || joined.device_key != note.device_key
            {
                its_organization = false;
                None
            } else if !joined.founded_at(here) {
                // Founded at another hub after all: it stays, and so does
                // the note.
                return false;
            } else {
                Some(kept)
            }
        }
        Some(Err(_)) => return false,
        Some(Ok(None)) | None => None,
    };
    // Else its keys, held here and named by no record.
    if record.is_none() {
        match client.organizations.holds_unnamed_keys(
            &note.keystore_class,
            note.person_key,
            note.device_key,
        ) {
            Ok(true) => {}
            // Nothing of it is this device's: the note goes, and only it.
            Ok(false) => return true,
            Err(_) => return false,
        }
    }
    if let Some(organization) = note.organization.as_ref().filter(|_| its_organization) {
        match hub.team_delete(organization) {
            Ok(()) => {}
            Err(HostingError::Hub(code)) if code == UNKNOWN => {}
            Err(_) => return false,
        }
    }
    if let Some(kept) = record {
        return client.gone(&kept).is_ok();
    }
    match client.organizations.forget_unnamed_keys(
        &note.keystore_class,
        note.person_key,
        note.device_key,
    ) {
        // Named by a record, they are that record's, and stay.
        Ok(()) | Err(RecordError::Exists) => true,
        Err(_) => false,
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
