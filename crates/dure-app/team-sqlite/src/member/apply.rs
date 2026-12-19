//! Writing what the rules decided of an organization's people, its
//! membership log and its invites. Changes are written in the order they
//! come: one transition may forget someone and add a person under the same
//! id or key.

use dure_team::host::Change;
use dure_team::id::{OrgId, PrincipalId};
use dure_team::identity;
use dure_team::member::{Charter, Device, Invite, Join, Person};
use dure_team::principal::{OrganizationKind, PrincipalFacts, Standing};
use dure_team::resource::Scope;
use rusqlite::{Connection, params};

use super::row::gone_columns;
use super::statement as sql;
use crate::error::StoreError;
use crate::row::{bound, json, name};

/// Writes one membership change.
pub(crate) fn write(
    connection: &Connection,
    organization: &OrgId,
    change: &Change,
) -> Result<(), StoreError> {
    let writer = Writer { connection };
    match change {
        Change::Found(charter) => writer.found(organization, charter),
        Change::AddPerson { facts, person } => {
            add_principal(connection, &person.id, facts).and_then(|()| writer.add_person(person))
        }
        Change::AddDevice(device) => writer.put_device(device),
        // A change to a row the rules read in the same state: one that is not
        // there refuses the whole transition, as the in-memory host does.
        Change::UseDevice { device, uses } => {
            let values = params![device.as_str(), bound(*uses)];
            sql::USE_DEVICE.write_one(connection, values)
        }
        Change::CertifyDevice(certificate) => {
            let values = params![certificate.statement.device.as_str(), json(certificate)?];
            sql::CERTIFY_DEVICE.write_one(connection, values)
        }
        Change::Record { entry, hash } => writer.record(entry, hash),
        Change::Supersede { by, entry, hash } => {
            let values = params![by.as_str(), json(entry)?, name(hash)?];
            sql::SUPERSEDE.write_one(connection, values)
        }
        Change::AddInvite { facts, invite } => {
            add_principal(connection, &PrincipalId::of_invite(&invite.id), facts)
                .and_then(|()| writer.put_invite(sql::ADD_INVITE, invite))
        }
        Change::PutInvite(invite) => writer.put_invite(sql::PUT_INVITE, invite),
        Change::SetJoin { principal, join } => writer.set_join(principal, join),
        Change::TurnAway(person) => writer.end_standing(person),
        Change::Forget(person) => writer.forget(person),
        _ => Err(StoreError::Conflict("not a membership change")),
    }
}

/// Puts a principal on record: a person, an invite or an agent.
pub(crate) fn add_principal(
    connection: &Connection,
    id: &PrincipalId,
    facts: &PrincipalFacts,
) -> Result<(), StoreError> {
    let values = params![
        id.as_str(),
        facts.kind.as_str(),
        name(&facts.standing)?,
        facts.owner.as_ref().map(PrincipalId::as_str),
        facts.expires_at_ms,
    ];
    sql::ADD_PRINCIPAL.write_one(connection, values)
}

struct Writer<'a> {
    connection: &'a Connection,
}

impl Writer<'_> {
    fn found(&self, organization: &OrgId, charter: &Charter) -> Result<(), StoreError> {
        let person = (charter.kind == OrganizationKind::Personal).then_some(&charter.root);
        let values = params![
            organization.as_str(),
            name(&charter.kind)?,
            person.map(PrincipalId::as_str),
            charter.name,
            charter.root.as_str(),
        ];
        sql::FOUND.write_one(self.connection, values)?;
        // A personal organization's charter makes its one person.
        let scope = Scope::Organization(organization.clone());
        match charter.person(&scope) {
            Some((person, facts)) => add_principal(self.connection, &person, &facts),
            None => Ok(()),
        }
    }

    fn add_person(&self, person: &Person) -> Result<(), StoreError> {
        let (gone, gone_seq) = gone_columns(person.gone);
        let join = person.join.as_ref().map(JoinColumns::of).transpose()?;
        let join = join.unwrap_or_default();
        let values = params![
            person.id.as_str(),
            name(&person.key)?,
            person.handle.as_str(),
            person.display_name,
            person.role.as_str(),
            person.came.map(bound),
            gone,
            gone_seq,
            join.invite,
            join.commitment,
            join.request,
            join.answer,
            join.random,
            join.left_out,
        ];
        sql::ADD_PERSON.write_one(self.connection, values)
    }

    fn set_join(&self, person: &PrincipalId, join: &Join) -> Result<(), StoreError> {
        let join = JoinColumns::of(join)?;
        let values = params![
            person.as_str(),
            join.invite,
            join.commitment,
            join.request,
            join.answer,
            join.random,
            join.left_out,
        ];
        sql::SET_JOIN.write_one(self.connection, values)
    }

    fn put_device(&self, device: &Device) -> Result<(), StoreError> {
        let facts = device.facts();
        let certificate = device.certificate.as_ref().map(json).transpose()?;
        let values = params![
            device.id.as_str(),
            device.principal.as_str(),
            name(&facts.standing)?,
            device.keystore.as_str(),
            name(&device.key)?,
            device.kind.as_str(),
            device.added_at_ms,
            certificate,
            bound(device.uses),
        ];
        sql::PUT_DEVICE.write_one(self.connection, values)
    }

    fn put_invite(
        &self,
        statement: crate::statement::Statement,
        invite: &Invite,
    ) -> Result<(), StoreError> {
        let said = &invite.statement.statement;
        let attempt = invite.attempt.as_ref();
        let values = params![
            invite.id.as_str(),
            name(&said.key)?,
            said.by.as_str(),
            invite.expires_at_ms(),
            json(&invite.statement)?,
            invite.hellos,
            invite.cancelled,
            attempt
                .map(|attempt| name(&attempt.commitment))
                .transpose()?,
            attempt.map(|attempt| attempt.principal.as_str()),
            attempt.map(|attempt| attempt.device.as_str()),
        ];
        statement.write_one(self.connection, values)
    }

    /// Appends an entry to the membership log, and makes what it says hold
    /// for whoever the store has on record.
    fn record(
        &self,
        entry: &identity::LogEntry,
        hash: &identity::EntryHash,
    ) -> Result<(), StoreError> {
        let seq = entry.statement.seq;
        let values = params![bound(seq), json(entry)?, name(hash)?];
        sql::RECORD.write_one(self.connection, values)?;
        match &entry.statement.change {
            identity::Change::Member { member, .. } => {
                let principal = member.principal.as_str();
                let values = params![principal, name(&Standing::Active)?];
                sql::CERTIFY_PRINCIPAL.write(self.connection, values)?;
                sql::PERSON_CAME.write(self.connection, params![principal, bound(seq)])?;
            }
            identity::Change::Removal { departed, .. } => {
                self.take_out(&departed.principal, identity::Gone::Removed { seq })?;
            }
            identity::Change::Leave { departed } => {
                self.take_out(&departed.principal, identity::Gone::Left { seq })?;
            }
            identity::Change::Unknown => {}
        }
        Ok(())
    }

    fn take_out(&self, person: &PrincipalId, gone: identity::Gone) -> Result<(), StoreError> {
        self.end_standing(person)?;
        let (gone, gone_seq) = gone_columns(Some(gone));
        let values = params![person.as_str(), gone, gone_seq];
        sql::PERSON_GONE.write(self.connection, values)?;
        Ok(())
    }

    /// Their standing ends, if the store has them.
    fn end_standing(&self, person: &PrincipalId) -> Result<(), StoreError> {
        let values = params![person.as_str(), name(&Standing::Removed)?];
        sql::END_STANDING.write(self.connection, values)?;
        Ok(())
    }

    /// Someone the membership log never had, with their devices: as if they
    /// had never come.
    fn forget(&self, person: &PrincipalId) -> Result<(), StoreError> {
        let id = [person.as_str()];
        sql::FORGET_DEVICES.write(self.connection, id)?;
        sql::FORGET_PERSON.write(self.connection, id)?;
        sql::FORGET_PRINCIPAL.write(self.connection, id)?;
        Ok(())
    }
}

/// How someone asked to join, as the person's join columns hold it.
#[derive(Default)]
struct JoinColumns {
    invite: Option<String>,
    commitment: Option<String>,
    request: Option<String>,
    answer: Option<String>,
    random: Option<String>,
    left_out: Option<String>,
}

impl JoinColumns {
    fn of(join: &Join) -> Result<Self, StoreError> {
        Ok(Self {
            invite: Some(join.invite.as_str().to_string()),
            commitment: Some(name(&join.commitment)?),
            request: Some(json(&join.request)?),
            answer: join.answer.as_ref().map(json).transpose()?,
            random: join.random.as_ref().map(name).transpose()?,
            left_out: Some(json(&join.left_out)?),
        })
    }
}
