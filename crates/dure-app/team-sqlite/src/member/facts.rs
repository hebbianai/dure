//! What the rules ask of an organization's people, its membership log and
//! its invites, each a keyed lookup or a bounded page.

use dure_team::id::{DeviceId, Handle, InviteId, PrincipalId};
use dure_team::identity::{EntryHash, LogEntry, LogHead, LoggedPerson, PublicKey};
use dure_team::member::{Charter, Device, Invite, MAX_INVITE_HELLOS, Person};
use dure_team::names::role;
use dure_team::principal::Standing;
use rusqlite::{Connection, params};

use super::row;
use super::statement as sql;
use crate::error::StoreError;
use crate::row::{bound, counted, id, name};

type Found<T> = Result<T, StoreError>;

pub(crate) fn charter(connection: &Connection) -> Found<Option<Charter>> {
    sql::CHARTER.one(connection, [], row::charter)
}

pub(crate) fn person(connection: &Connection, id: &PrincipalId) -> Found<Option<Person>> {
    sql::PERSON.one(connection, [id.as_str()], row::person)
}

pub(crate) fn person_called(
    connection: &Connection,
    handle: &Handle,
) -> Found<Option<PrincipalId>> {
    let values = params![handle.as_str(), name(&Standing::Removed)?];
    sql::PERSON_CALLED.one(connection, values, id)
}

pub(crate) fn uncertified(
    connection: &Connection,
    after: Option<&PrincipalId>,
    limit: usize,
) -> Found<Vec<Person>> {
    let after = after.map_or("", PrincipalId::as_str);
    sql::UNCERTIFIED.many(connection, params![after, bound(limit)], row::person)
}

pub(crate) fn membership_after(
    connection: &Connection,
    seq: u64,
    limit: usize,
) -> Found<Vec<LogEntry>> {
    let values = params![bound(seq), bound(limit)];
    sql::MEMBERSHIP_AFTER.many(connection, values, row::entry)
}

pub(crate) fn superseded(connection: &Connection, hash: &EntryHash) -> Found<Option<LogEntry>> {
    sql::SUPERSEDED.one(connection, [name(hash)?], row::entry)
}

pub(crate) fn superseded_after(
    connection: &Connection,
    count: u64,
    limit: usize,
) -> Found<Vec<LogEntry>> {
    let values = params![bound(count), bound(limit)];
    sql::SUPERSEDED_AFTER.many(connection, values, row::entry)
}

pub(crate) fn superseded_by(connection: &Connection, sender: &PrincipalId) -> Found<u64> {
    counted(sql::SUPERSEDED_BY.number(connection, [sender.as_str()])?)
}

pub(crate) fn device(connection: &Connection, id: &DeviceId) -> Found<Option<Device>> {
    sql::DEVICE_RECORD.one(connection, [id.as_str()], row::device)
}

/// A person's own key first; then the first device on record that has it.
pub(crate) fn key_holder(connection: &Connection, key: &PublicKey) -> Found<Option<PrincipalId>> {
    let key = name(key)?;
    match sql::PERSON_BY_KEY.one(connection, [&key], id)? {
        Some(person) => Ok(Some(person)),
        None => sql::DEVICE_HOLDER.one(connection, [&key], id),
    }
}

pub(crate) fn invite(connection: &Connection, id: &InviteId) -> Found<Option<Invite>> {
    sql::INVITE.one(connection, [id.as_str()], row::invite)
}

pub(crate) fn invite_by_key(connection: &Connection, key: &PublicKey) -> Found<Option<Invite>> {
    sql::INVITE_BY_KEY.one(connection, [name(key)?], row::invite)
}

pub(crate) fn open_invites(connection: &Connection, now_ms: i64, limit: usize) -> Found<usize> {
    let values = params![now_ms, MAX_INVITE_HELLOS, bound(limit)];
    let open = sql::OPEN_INVITES.number(connection, values)?;
    usize::try_from(open).map_err(|why| StoreError::corrupt("count", why))
}

pub(crate) fn head(connection: &Connection) -> Found<Option<LogHead>> {
    sql::MEMBERSHIP_HEAD.one(connection, [], row::head)
}

pub(crate) fn hash_at(connection: &Connection, seq: u64) -> Found<Option<EntryHash>> {
    sql::MEMBERSHIP_HASH.one(connection, [bound(seq)], row::hash)
}

pub(crate) fn logged(connection: &Connection, id: &PrincipalId) -> Found<Option<LoggedPerson>> {
    Ok(person(connection, id)?.as_ref().and_then(Person::logged))
}

pub(crate) fn key_was_given(connection: &Connection, key: &PublicKey) -> Found<bool> {
    Ok(sql::KEY_WAS_GIVEN
        .one(connection, [name(key)?], |_| Ok(()))?
        .is_some())
}

pub(crate) fn has_other_owner(connection: &Connection, person: &PrincipalId) -> Found<bool> {
    let values = params![role::ORGANIZATION_OWNER, person.as_str()];
    Ok(sql::OTHER_OWNER
        .one(connection, values, |_| Ok(()))?
        .is_some())
}
