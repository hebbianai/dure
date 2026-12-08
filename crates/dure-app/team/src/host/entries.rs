//! The membership log at its host: taking the next entry, and reading it.
//!
//! Who is in an organization is what its owners signed, in one numbered list
//! that every app keeps and checks. The host adds to the list only what may
//! follow ([`Trust::next_entry`](crate::identity::Trust::next_entry)), and
//! makes what an entry says hold here in the same transition.

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::directory::Arrival;
use super::{Change, Host, Refusal, Reply};
use crate::id::{PrincipalId, RoleName};
use crate::identity::{self, Departed, DeviceCertificate, InvalidEntry, LogEntry, LogHead, Member};
use crate::member::Person;
use crate::names::{action, role};
use crate::policy::{Actor, Context, MAX_PAGE, Subject};

/// An entry of the log, and for one that let someone in, their own word on
/// the device they are on.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Logged {
    pub entry: LogEntry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceCertificate>,
}

/// A page of the log, in its order.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MembersPage {
    pub entries: Vec<Logged>,
    /// Whether more entries follow the last one of this page.
    pub more: bool,
}

/// What a signature on an entry is called when it does not hold.
fn called(change: &identity::Change) -> &'static str {
    match change {
        identity::Change::Removal { .. } => "removal",
        identity::Change::Leave { .. } => "leave",
        identity::Change::Member { .. } | identity::Change::Unknown => "member_certificate",
    }
}

impl Host<'_> {
    /// Where the log stands once it holds `entry`, or why it may not.
    fn follows(&self, entry: &LogEntry) -> Result<LogHead, Refusal> {
        let root_key = self.root_key()?;
        self.trust(&root_key).next_entry(entry).map_err(|why| {
            let rule = |name: &'static str| Refusal::InvalidEntry(name.into());
            match why {
                InvalidEntry::OutOfOrder { newest } => Refusal::LogOutOfOrder { seq: newest },
                InvalidEntry::OtherHistory => Refusal::LogOutOfOrder {
                    seq: self.facts.head().seq,
                },
                InvalidEntry::NotTheRoot | InvalidEntry::Signature => {
                    Refusal::InvalidSignature(called(&entry.statement.change).into())
                }
                InvalidEntry::NotAnOwner => rule("not_an_owner"),
                InvalidEntry::AlreadyIn => rule("already_in"),
                InvalidEntry::NotIn => rule("not_in"),
                InvalidEntry::LastOwner => rule("last_owner"),
                InvalidEntry::Themselves => rule("self"),
                InvalidEntry::UnknownChange => Refusal::Unsupported,
            }
        })
    }

    /// The entry with this number.
    fn entry(&self, seq: u64) -> Option<LogEntry> {
        self.facts
            .membership_after(seq.checked_sub(1)?, 1)
            .into_iter()
            .next()
            .filter(|entry| entry.statement.seq == seq)
    }

    /// The entry that let `person` in.
    pub(super) fn certificate_of(&self, person: &Person) -> Option<LogEntry> {
        self.entry(person.came?)
    }

    /// The entry with which `person` is gone.
    pub(super) fn departure_of(&self, person: &Person) -> Option<LogEntry> {
        self.entry(person.gone?)
    }

    /// The certificates that make `owner` one, from the root's to theirs:
    /// each was signed by the one before it. Every step goes to an earlier
    /// entry, so it ends.
    pub(super) fn introduced(&self, owner: &PrincipalId) -> Vec<LogEntry> {
        let mut certificates = Vec::new();
        let mut next = Some(owner.clone());
        while let Some(who) = next.take() {
            let person = self.facts.person_record(&who);
            let Some(entry) = person.and_then(|person| self.certificate_of(&person)) else {
                break;
            };
            if let identity::Change::Member { by, .. } = &entry.statement.change {
                next = (by != &who).then(|| by.clone());
            }
            certificates.push(entry);
        }
        certificates.reverse();
        certificates
    }

    /// The log after entry `after`, for whoever may read the organization.
    pub(super) fn members_page(
        &self,
        actor: &Actor,
        context: &Context,
        after: u64,
        limit: usize,
    ) -> Result<MembersPage, Refusal> {
        self.allow(
            actor,
            action::of(action::ORGANIZATION_READ),
            &self.organization_ref(),
            context,
        )?;
        let limit = limit.clamp(1, MAX_PAGE);
        let mut entries = self.facts.membership_after(after, limit + 1);
        let more = entries.len() > limit;
        entries.truncate(limit);
        let entries = entries
            .into_iter()
            .map(|entry| Logged {
                device: match &entry.statement.change {
                    identity::Change::Member { member, .. } => self
                        .devices_of(&member.principal)
                        .into_iter()
                        .find_map(|device| device.certificate),
                    _ => None,
                },
                entry,
            })
            .collect();
        Ok(MembersPage { entries, more })
    }
}

impl Draft<'_> {
    /// Whether the log holds exactly this entry already. An entry has one
    /// place, so a command that brings it again is done.
    pub(super) fn is_recorded(&self, entry: &LogEntry) -> bool {
        self.host.entry(entry.statement.seq).as_ref() == Some(entry)
    }

    /// Adds an entry the log may have next.
    fn record(&mut self, entry: &LogEntry, head: LogHead) {
        self.changes.push(Change::Record {
            entry: Box::new(entry.clone()),
            hash: head.hash,
        });
    }

    /// Lets in someone on record, as `as_role`, by the entry that says so.
    /// An owner is a member too: what an open channel gives members, and
    /// what a conversation asks of one, holds for them.
    pub(super) fn let_in(
        &mut self,
        person: &PrincipalId,
        as_role: &RoleName,
        entry: &LogEntry,
    ) -> Result<(), Refusal> {
        let head = self.host.follows(entry)?;
        self.record(entry, head);
        let organization = self.host.organization_ref();
        let subject = Subject::Principal { id: person.clone() };
        self.grant(subject, as_role.clone(), &organization)?;
        if as_role.as_str() == role::ORGANIZATION_OWNER {
            self.grant_to(person, role::ORGANIZATION_MEMBER, &organization)?;
        }
        Ok(())
    }

    /// Takes someone out by the entry that says so. The policy asks standing
    /// before any row, so every place they had is closed at once, however
    /// many there are.
    fn take_out(&mut self, departed: &Departed, entry: &LogEntry) -> Result<(), Refusal> {
        let head = self.host.follows(entry)?;
        self.record(entry, head);
        // The rows that say what they were here go too, so whoever holds one
        // is someone who is here.
        let organization = self.host.organization_ref();
        for row in self.host.facts.own_rows(&departed.principal, &organization) {
            self.changes.push(Change::RevokeRelation(row));
        }
        self.disconnect(&departed.principal);
        Ok(())
    }

    /// Takes a member out, on the word of the owner who sends it.
    pub(super) fn remove_member(
        &mut self,
        actor: &Actor,
        statement: &LogEntry,
    ) -> Result<Reply, Refusal> {
        self.allow(actor, action::MEMBER_REVOKE, &self.host.organization_ref())?;
        if self.is_recorded(statement) {
            return Ok(Reply::Done);
        }
        match &statement.statement.change {
            identity::Change::Removal { by, departed } if by == &actor.principal => {
                self.take_out(departed, statement)?;
                Ok(Reply::Done)
            }
            _ => Err(Refusal::InvalidSignature("removal".into())),
        }
    }

    /// Lets someone go, on their own word.
    pub(super) fn leave_organization(
        &mut self,
        actor: &Actor,
        statement: &LogEntry,
    ) -> Result<Reply, Refusal> {
        self.allow(
            actor,
            action::ORGANIZATION_LEAVE,
            &self.host.organization_ref(),
        )?;
        match &statement.statement.change {
            identity::Change::Leave { departed } if departed.principal == actor.principal => {
                self.take_out(departed, statement)?;
                Ok(Reply::Done)
            }
            _ => Err(Refusal::InvalidSignature("leave".into())),
        }
    }

    /// Takes an entry this host does not have, from any member: it was
    /// restored from an older copy, and the entry proves itself. One entry at
    /// a time, the next one each time.
    pub(super) fn extend_log(
        &mut self,
        actor: &Actor,
        entry: &LogEntry,
        device: Option<&DeviceCertificate>,
    ) -> Result<Reply, Refusal> {
        self.allow(
            actor,
            action::MEMBERSHIP_EXTEND,
            &self.host.organization_ref(),
        )?;
        if self.is_recorded(entry) {
            return Ok(Reply::Done);
        }
        match &entry.statement.change {
            identity::Change::Member { member, .. } => self.take_back(member, entry, device)?,
            identity::Change::Removal { departed, .. } | identity::Change::Leave { departed } => {
                self.take_out(departed, entry)?;
            }
            identity::Change::Unknown => return Err(Refusal::Unsupported),
        }
        Ok(Reply::Done)
    }

    /// Puts a member on record again whom only the log still has, on the
    /// device they certified. What conversations they were in is lost with
    /// the copy.
    fn take_back(
        &mut self,
        member: &Member,
        entry: &LogEntry,
        device: Option<&DeviceCertificate>,
    ) -> Result<(), Refusal> {
        self.host.follows(entry)?;
        let known = self.host.facts.person_record(&member.principal);
        // They waited here when the copy was made.
        if known.is_some_and(|person| &person.member() == member) {
            return self.let_in(&member.principal, &member.role, entry);
        }
        let organization = self.host.organization;
        let device = device
            .filter(|device| {
                device.statement.principal == member.principal
                    && device.holds(organization, &member.person_key, self.host.keys)
            })
            .ok_or(Refusal::InvalidSignature("device_certificate".into()))?;
        let facts = self.host.facts;
        let certified = &device.statement;
        if facts.person_record(&member.principal).is_some()
            || facts.device_record(&certified.device).is_some()
            || facts.key_used(&member.person_key)
            || facts.key_used(&certified.device_key)
        {
            return Err(Refusal::KeyInUse);
        }
        // Whoever only waits under the handle gives way to whom it belongs.
        if let Some(holder) = facts.person_called(&member.handle) {
            let waits = facts
                .person_record(&holder)
                .is_some_and(|person| person.came.is_none());
            if !waits {
                return Err(Refusal::InvalidEntry("already_in".into()));
            }
            self.turn_away(&holder);
        }
        self.put_on_record(Arrival {
            member: member.clone(),
            device: certified.clone(),
            waits_until_ms: self.context.now_ms,
            certificate: Some(device.clone()),
            join: None,
        });
        self.let_in(&member.principal, &member.role, entry)
    }
}
