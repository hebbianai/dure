//! Which keys on servers a removed phone's removal takes, and which it leaves
//! alone (#5697).
//!
//! # One key, several pairings
//!
//! Hmux keeps one record for each pairing. A server holds the phone's key once,
//! and turning a server on writes it into every record of that key. So a record
//! that is still there from before the removal may name servers the person
//! turned on since, next to those that could not be reached.
//!
//! # What the removal takes
//!
//! - Every server in the records from before it, one record at a time, as long
//!   as nothing was turned on since.
//! - After that only the servers still owed, each by its own switch, for a
//!   pairing that stays in use. Its record is never dropped.
//! - Nothing of a record made after it: the pairing in use is recorded again
//!   under the ID it had.
//!
//! # When it can't tell
//!
//! [`turn_on`] notes a server before its key is sent. A note counts once Dure
//! knows that the server was turned on after the removal: no record named the
//! server when the note was written, or Hmux has answered. [`turn_off`] takes it
//! back before the server is asked. Without such a note,
//! and where a server has no switch of its own, the removal takes the key and
//! names the server ([`RemovedPhone::taken`]).
//!
//! All of this runs under [`crate::mobile_pairing::one_removal_at_a_time`].

use super::removed_phones::{RemovedPhone, RemovedPhones};
use crate::mobile_pairing::{
    pairings_listed, AccessOutcome, KeyRemovalError, PairingRevokeFailure,
};
use serde::{Deserialize, Serialize};
use tauri::Manager as _;

/// Where a server is, as both Hmux's records and Dure's list of servers say it.
/// Two routes to one address may end at two machines.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Route {
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) user: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) ssh_config_alias: Option<String>,
}

/// A server turned on for a phone while an earlier pairing of it was still being
/// removed.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct TurnedOn {
    /// The pairing it was turned on for.
    device_id: String,
    server: Route,
    /// Whether it is certain that this came after the removal.
    certain: bool,
}

/// One of Hmux's records, as `hmux pair list --json` prints it.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Record {
    device_id: String,
    fingerprint: String,
    paired_at_unix_ms: Option<u64>,
    hosts: Vec<Row>,
}

/// A server in a [`Record`].
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub(crate) struct Row {
    pub(crate) id: String,
    pub(crate) name: String,
    #[serde(flatten)]
    address: Address,
    pub(crate) auth: String,
    pub(crate) key_path: Option<String>,
    host_key_fingerprint: Option<String>,
    pub(crate) this_laptop: bool,
    installed: bool,
    failure: Option<String>,
}

/// [`Route`] with the names Hmux's records have.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
struct Address {
    host: String,
    port: u16,
    user: String,
    ssh_config_alias: Option<String>,
}

impl Row {
    pub(crate) fn route(&self) -> Route {
        let Address {
            host,
            port,
            user,
            ssh_config_alias,
        } = self.address.clone();
        Route {
            host,
            port,
            user,
            ssh_config_alias,
        }
    }

    fn is(&self, server: &Route) -> bool {
        !self.this_laptop && self.route() == *server
    }

    /// As Hmux's `same_account`: another route counts only with the same host
    /// key.
    fn same_account(&self, other: &Row) -> bool {
        let (one, two) = (&self.address, &other.address);
        let pin = self.host_key_fingerprint.as_deref();
        !self.this_laptop
            && !other.this_laptop
            && (&one.host, one.port, &one.user) == (&two.host, two.port, &two.user)
            && (one.ssh_config_alias == two.ssh_config_alias
                || pin.is_some_and(|pin| {
                    !pin.is_empty() && other.host_key_fingerprint.as_deref() == Some(pin)
                }))
    }
}

impl Record {
    /// As Hmux's `may_hold_key`: a server that was never sent the key has no host
    /// key on record, and a second route to one that gave it up is only kept as
    /// such.
    fn may_hold(&self, row: &Row) -> bool {
        row.installed
            || row.this_laptop
            || (row.host_key_fingerprint.is_some()
                && (row.failure.is_some()
                    || !self.hosts.iter().any(|other| {
                        other.address.ssh_config_alias != row.address.ssh_config_alias
                            && other.same_account(row)
                    })))
    }
}

/// Hmux's records and what changes them.
pub(crate) trait Records {
    /// What `hmux pair list --json` prints.
    fn list(&self) -> Result<String, String>;
    /// Take every key the pairing `id` has on record and drop its record, as
    /// [`super::phones::SshInvites::revoke`] says.
    fn revoke(
        &self,
        id: &str,
        forget_unreachable: bool,
    ) -> Result<Vec<PairingRevokeFailure>, KeyRemovalError>;
    /// Take the key of the pairing `id` from the one server `row` names, for all
    /// pairings of that key.
    fn off(&self, id: &str, row: &Row) -> Result<AccessOutcome, String>;
}

/// Whose keys a step of a removal takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Whose {
    /// The removed device's own. Its record goes as well.
    Own,
    /// Those of the other pairings the phone had then.
    Others,
}

/// What a step of a removal left.
#[derive(Debug, Default)]
pub(crate) struct Taken {
    /// The servers that keep a key.
    pub(crate) left: Vec<PairingRevokeFailure>,
    /// None of the phone's servers is left, but a record of the removed device
    /// can't go yet.
    pub(crate) again: bool,
}

/// Hmux's records as one removal sees them.
struct Look {
    removal: RemovedPhone,
    records: Vec<Record>,
    /// The other devices that are being removed.
    removing: Vec<String>,
}

fn records_of(listing: &str) -> Result<Vec<Record>, String> {
    #[derive(Deserialize)]
    struct Listing {
        devices: Vec<Record>,
    }
    serde_json::from_str::<Listing>(listing)
        .map(|listing| listing.devices)
        .map_err(|error| format!("Could not parse the paired device list: {error}"))
}

impl Look {
    fn of_key<'a>(&'a self, key: &'a str) -> impl Iterator<Item = (&'a Record, &'a Row)> {
        self.records
            .iter()
            .filter(move |record| !key.is_empty() && record.fingerprint == key)
            .flat_map(|record| record.hosts.iter().map(move |row| (record, row)))
    }

    /// Whether `record` is one the phone had when it was removed. One made again
    /// since is not, though it has the same ID.
    fn is_from_before(&self, record: &Record) -> bool {
        let others = self.removal.pairings.iter().flatten();
        record.device_id == self.removal.device_id
            || (others.into_iter().any(|id| *id == record.device_id)
                && record
                    .paired_at_unix_ms
                    .is_none_or(|at| at <= self.removal.removed_at_ms))
    }

    /// Whether the phone with `key` still has the pairing `id`.
    fn is_in_use(&self, id: &str, key: &str) -> bool {
        id != self.removal.device_id
            && !self.removing.iter().any(|other| other == id)
            && self
                .records
                .iter()
                .any(|record| record.device_id == id && record.fingerprint == key)
    }

    /// Whether `row` was turned on after the removal, for a pairing that is
    /// still in use.
    fn is_later(&self, record: &Record, row: &Row) -> bool {
        let key = &record.fingerprint;
        self.removal.later.iter().any(|note| {
            note.certain
                && self.is_in_use(&note.device_id, key)
                && self
                    .of_key(key)
                    .any(|(_, other)| other.is(&note.server) && other.same_account(row))
        })
    }

    /// Whether a pairing that this removal has nothing to do with has the key
    /// there too. Hmux leaves it there for that one.
    fn is_shared(&self, record: &Record, row: &Row) -> bool {
        self.of_key(&record.fingerprint).any(|(other, theirs)| {
            !self.is_from_before(other)
                && !self.removing.contains(&other.device_id)
                && theirs.installed
                && theirs.same_account(row)
        })
    }

    /// Whether Hmux keeps the key at `row` when it drops `record`.
    fn outlives(&self, record: &Record, row: &Row) -> bool {
        self.of_key(&record.fingerprint).any(|(other, theirs)| {
            other.device_id != record.device_id && theirs.installed && theirs.same_account(row)
        })
    }

    /// Whether `row`, which the removal takes, may have been turned on since.
    fn is_untold(&self, record: &Record, row: &Row) -> bool {
        let removal = &self.removal;
        // The person removed that pairing as well, with all its servers.
        let id = &record.device_id;
        if *id != removal.device_id && self.removing.contains(id) {
            return false;
        }
        let began = removal.later.iter().any(|note| {
            !note.certain
                && row.is(&note.server)
                && self.is_in_use(&note.device_id, &record.fingerprint)
        });
        // The last try named all it could not reach. Another way than Dure's
        // own switch leaves no note.
        began || (removal.asked && removal.unsure.is_none() && !removal.keeps_key(&row.name))
    }

    fn has_key_at(&self, key: &str, row: &Row) -> bool {
        self.of_key(key)
            .any(|(record, other)| record.may_hold(other) && other.same_account(row))
    }
}

/// [`take`] for the removals of this app.
pub(crate) fn take_in(
    app: &tauri::AppHandle,
    hmux: &impl Records,
    device_id: &str,
    whose: Whose,
    forget_unreachable: bool,
) -> Result<Taken, KeyRemovalError> {
    let state = app.state::<super::commands::HubState>();
    let removed = super::commands::removed_phones(app, &state);
    take(hmux, &removed, device_id, whose, forget_unreachable)
}

/// Take the keys of a removal. What was turned on for the phone since stays, and
/// what is taken although it may be such a one is named.
pub(super) fn take(
    hmux: &impl Records,
    removed: &RemovedPhones<'_>,
    device_id: &str,
    whose: Whose,
    forget_unreachable: bool,
) -> Result<Taken, KeyRemovalError> {
    let mut taken = Taken::default();
    // Read here and not by who asks: a server may be turned on until this has
    // its turn.
    let Some((removal, removing)) = removed.for_a_try(device_id)? else {
        return Ok(taken);
    };
    let ids = match whose {
        Whose::Own => vec![device_id.to_string()],
        Whose::Others => removal.pairings.clone().unwrap_or_default(),
    };
    if ids.is_empty() {
        return Ok(taken);
    }
    let listing = hmux.list()?;
    let listed = pairings_listed(&listing, &ids)?;
    let mut look = Look {
        records: records_of(&listing)?,
        removing,
        removal,
    };
    for id in listed {
        let Some(record) = look.records.iter().find(|one| one.device_id == id) else {
            continue;
        };
        if !look.is_from_before(record) {
            continue;
        }
        let record = record.clone();
        take_one(
            hmux,
            removed,
            &mut look,
            &record,
            whose,
            forget_unreachable,
            &mut taken,
        )?;
    }
    Ok(taken)
}

fn take_one(
    hmux: &impl Records,
    removed: &RemovedPhones<'_>,
    look: &mut Look,
    record: &Record,
    whose: Whose,
    forget_unreachable: bool,
    taken: &mut Taken,
) -> Result<(), KeyRemovalError> {
    let (id, key) = (&record.device_id, &record.fingerprint);
    let (later, before): (Vec<&Row>, Vec<&Row>) = record
        .hosts
        .iter()
        .filter(|row| record.may_hold(row))
        .partition(|row| look.is_later(record, row));
    let owed: Vec<&Row> = before
        .into_iter()
        .filter(|row| !look.is_shared(record, row))
        .collect();
    let one_by_one = match whose {
        Whose::Own => later.iter().any(|row| !look.outlives(record, row)),
        Whose::Others => !later.is_empty(),
    };
    let untold: Vec<&Row> = match whose {
        // Dropping this record leaves the key where another one has it.
        Whose::Own if !one_by_one => Vec::new(),
        _ => {
            let untold = owed.iter().filter(|row| look.is_untold(record, row));
            untold.copied().collect()
        }
    };
    if one_by_one {
        let naming = Naming::begin(removed, look, &untold);
        let left = switch_off(hmux, id, &owed);
        // Each switch is for all records of the key.
        look.records = records_of(&hmux.list()?)?;
        naming.end(look, key, left.as_deref().unwrap_or_default());
        if let Some(left) = left {
            taken.left.extend(left);
            taken.again |= whose == Whose::Own;
            return Ok(());
        }
    }
    // As a whole. Where a switch is missing, the phone must lose its keys all the
    // same, so what was turned on since goes with them.
    let named: Vec<&Row> = match one_by_one {
        true => later.iter().copied().chain(untold).collect(),
        false => untold,
    };
    let naming = Naming::begin(removed, look, &named);
    let answer = hmux.revoke(id, forget_unreachable);
    let listing = match named.is_empty() {
        true => None,
        false => Some(hmux.list()),
    };
    let mut left = answer?;
    if let Some(listing) = listing {
        look.records = records_of(&listing?)?;
        naming.end(look, key, &left);
    }
    if !one_by_one && !later.is_empty() {
        // Hmux also asks the servers that keep the key to go on without this
        // record. One that doesn't answer has nothing left to take.
        let before = left.len();
        left.retain(|one| {
            owed.iter().any(|row| row.name == one.name)
                || !later.iter().any(|row| row.name == one.name)
        });
        taken.again |= left.len() < before && !forget_unreachable;
    }
    taken.left.extend(left);
    Ok(())
}

/// Take the key from each of `owed` with its own switch, and return those that
/// keep it. None where one of them has no switch.
fn switch_off(hmux: &impl Records, id: &str, owed: &[&Row]) -> Option<Vec<PairingRevokeFailure>> {
    let mut left = Vec::new();
    for row in owed {
        // Only dropping the record changes this computer's own file, and the
        // switch asks no server whose host key was never recorded.
        if row.this_laptop || row.host_key_fingerprint.is_none() {
            return None;
        }
        let (failure, connection_only) = match hmux.off(id, row).inspect_err(|error| {
            eprintln!("[hub] Could not turn a removed phone's server off: {error}");
        }) {
            Err(_) | Ok(AccessOutcome::UpdateRequired) => return None,
            Ok(AccessOutcome::Removed) => continue,
            Ok(AccessOutcome::ConnectionsPending) => ("Hmux could not check this connection", true),
            Ok(AccessOutcome::IdentityChanged) => (
                "The host key recorded for this server is no longer among the trusted ones. \
                 Nothing was removed there",
                false,
            ),
            Ok(AccessOutcome::Unmanaged) => (
                "A separate entry allows this phone to connect. Remove it manually from \
                 authorized_keys",
                false,
            ),
            Ok(_) => (
                "The server could not be reached or did not confirm the removal",
                false,
            ),
        };
        left.push(PairingRevokeFailure {
            name: row.name.clone(),
            failure: failure.into(),
            connection_only,
        });
    }
    Some(left)
}

/// Names the servers whose key goes although the person may have turned them on
/// since. Written down before, so that a crash leaves no key gone unsaid.
struct Naming<'a, 'b> {
    removed: &'a RemovedPhones<'b>,
    device_id: String,
    before: Vec<String>,
    rows: Vec<Row>,
}

impl<'a, 'b> Naming<'a, 'b> {
    fn begin(removed: &'a RemovedPhones<'b>, look: &Look, rows: &[&Row]) -> Self {
        let device_id = look.removal.device_id.clone();
        let rows: Vec<Row> = rows.iter().map(|row| (*row).clone()).collect();
        let before = match rows.is_empty() {
            true => Vec::new(),
            false => removed.get(&device_id).unwrap_or_default().taken,
        };
        let naming = Self {
            removed,
            device_id,
            before,
            rows,
        };
        naming.write(|_| true);
        naming
    }

    fn write(&self, went: impl Fn(&Row) -> bool) {
        if self.rows.is_empty() {
            return;
        }
        let mut names = self.before.clone();
        // One that a try named before it ended, and did not take.
        names.retain(|name| !self.rows.iter().any(|row| row.name == *name));
        for row in self.rows.iter().filter(|row| went(row)) {
            if !names.contains(&row.name) {
                names.push(row.name.clone());
            }
        }
        self.removed
            .update(&self.device_id, |phone| phone.taken = names);
    }

    /// Keeps only those that did go, by the records as they are now. All stay
    /// named where those can't be read.
    fn end(self, look: &Look, key: &str, left: &[PairingRevokeFailure]) {
        self.write(|row| {
            let kept = left
                .iter()
                .any(|one| !one.connection_only && one.name == row.name);
            !kept && !look.has_key_at(key, row)
        });
    }
}

/// Turn `server` on for the pairing `device_id` with `send`, and note it for
/// every removal that is under way, before the key goes out. `server` is asked
/// again after that: the person may edit the server meanwhile. `names` says
/// whether Hmux has the address on record for that phone already.
pub(super) fn turn_on<E>(
    removed: &RemovedPhones<'_>,
    device_id: &str,
    server: impl Fn() -> Option<Route>,
    names: impl FnOnce(&Route) -> bool,
    send: impl FnOnce() -> Result<AccessOutcome, E>,
) -> Result<AccessOutcome, E> {
    // Before anything else is asked: what begins from here on comes after this.
    let under_way = removed.read().unwrap_or_default();
    let under_way: Vec<String> = under_way.into_iter().map(|one| one.device_id).collect();
    let Some(route) = (!under_way.is_empty()).then(&server).flatten() else {
        return send();
    };
    let note = TurnedOn {
        certain: !names(&route),
        device_id: device_id.to_string(),
        server: route,
    };
    let new = removed.note(&note, &under_way);
    let answer = send();
    match answer {
        Ok(
            AccessOutcome::Added
            | AccessOutcome::ConnectionsPending
            | AccessOutcome::Unmanaged
            | AccessOutcome::Unreachable,
        ) if server().as_ref() == Some(&note.server) => removed.settle_note(&note),
        // Nothing was sent, so the key that is there is the one from before.
        Ok(
            AccessOutcome::NotSent
            | AccessOutcome::UpdateRequired
            | AccessOutcome::IdentityChanged
            | AccessOutcome::DestinationChanged,
        ) => removed.withdraw_note(&note, &new),
        _ => {}
    }
    answer
}

/// Turn a server off with `send`. It is the removals' again before the switch is
/// asked, which may not reach the server: a later try has to take the key then.
/// `is_it` says whether a pairing and a server are those that are switched.
pub(super) fn turn_off<E, I: Fn(&str, &Route) -> bool>(
    removed: &RemovedPhones<'_>,
    is_it: impl FnOnce() -> I,
    send: impl FnOnce() -> Result<AccessOutcome, E>,
) -> Result<AccessOutcome, E> {
    let no_note = |phones: Vec<RemovedPhone>| phones.iter().all(|phone| phone.later.is_empty());
    if removed.read().is_ok_and(no_note) {
        return send();
    }
    let is_it = is_it();
    let withdraw = || {
        removed.update_all(|phone| {
            let notes = &mut phone.later;
            notes.retain(|one| !is_it(&one.device_id, &one.server));
        })
    };
    let withdrawn = withdraw();
    let answer = send();
    if !withdrawn {
        withdraw();
    }
    answer
}

impl TurnedOn {
    fn is_of(&self, other: &Self) -> bool {
        self.device_id == other.device_id && self.server == other.server
    }
}

impl RemovedPhones<'_> {
    /// Adds `note` to the removals `under_way`, and returns those that had none
    /// such.
    fn note(&self, note: &TurnedOn, under_way: &[String]) -> Vec<String> {
        let mut new = Vec::new();
        self.update_all(|phone| {
            if !under_way.contains(&phone.device_id) {
                return;
            }
            match phone.later.iter_mut().find(|one| one.is_of(note)) {
                Some(before) => before.certain |= note.certain,
                None => {
                    phone.later.push(note.clone());
                    new.push(phone.device_id.clone());
                }
            }
        });
        new
    }

    /// Only where it was noted before: a removal that began since came after
    /// the server was turned on.
    fn settle_note(&self, note: &TurnedOn) {
        self.update_all(|phone| {
            for one in phone.later.iter_mut().filter(|one| one.is_of(note)) {
                one.certain = true;
            }
        });
    }

    fn withdraw_note(&self, note: &TurnedOn, from: &[String]) {
        self.update_all(|phone| {
            if from.contains(&phone.device_id) {
                phone.later.retain(|one| !one.is_of(note));
            }
        });
    }
}

#[cfg(test)]
#[path = "removed_keys_tests.rs"]
pub(super) mod tests;
