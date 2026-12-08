//! The membership log at its host: taking the next entry, and reading it.
//!
//! Who is in an organization is what its owners signed, in one numbered list
//! that every app keeps and checks. The host adds to the list only what may
//! follow ([`Trust::next_entry`](crate::identity::Trust::next_entry)), and
//! makes what an entry says hold here in the same transition.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::directory::{Arrival, check_kind};
use super::{Change, Host, Refusal, Reply};
use crate::admission::ORGANIZATION_SUPERSEDED;
use crate::id::{PrincipalId, RoleName};
use crate::identity::{
    self, Broken, Departed, DeviceCertificate, InvalidEntry, LogEntry, LogHead, MEMBER_DEVICE,
    Member, NoAuthority, PublicKey,
};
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
    /// Entries some app had in its log where this one has others, each after
    /// the one it follows. They come once the log was read to its newest
    /// entry, because a reader judges them by what it says.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub superseded: Vec<Logged>,
    /// Whether more of either follow this page.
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
    /// Where the log stands once it holds `entry`, or why it may not. `None`
    /// when it has exactly this entry: a command that brings it again is done.
    fn follows(&self, entry: &LogEntry) -> Result<Option<LogHead>, Refusal> {
        let root_key = self.root_key()?;
        let rule = |name: &'static str| Refusal::InvalidEntry(name.into());
        Err(match self.trust(&root_key).next_entry(entry) {
            Ok(head) => return Ok(Some(head)),
            Err(InvalidEntry::Broken(broken)) => match broken {
                Broken::Held => return Ok(None),
                Broken::OutOfOrder { newest } => Refusal::LogOutOfOrder { seq: newest },
                Broken::OtherHistory { ours } => Refusal::LogConflict(ours),
                Broken::NotTheRoot | Broken::Signature => {
                    Refusal::InvalidSignature(called(&entry.statement.change).into())
                }
                Broken::UnknownChange => Refusal::Unsupported,
            },
            Err(InvalidEntry::NoAuthority(missing)) => match missing {
                // A host goes by its log alone, and has seen no one go
                // besides.
                NoAuthority::NotAnOwner | NoAuthority::SeenGone => rule("not_an_owner"),
                NoAuthority::AlreadyIn => rule("already_in"),
                NoAuthority::NotIn => rule("not_in"),
                NoAuthority::LastOwner => rule("last_owner"),
                NoAuthority::Themselves => rule("self"),
            },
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
        self.entry(person.gone?.seq())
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

    /// The log after entry `after`, and behind it what is kept beside it, for
    /// whoever may read the organization.
    pub(super) fn members_page(
        &self,
        actor: &Actor,
        context: &Context,
        after: u64,
        superseded_after: u64,
        limit: usize,
    ) -> Result<MembersPage, Refusal> {
        self.allow(
            actor,
            action::of(action::ORGANIZATION_READ),
            &self.organization_ref(),
            context,
        )?;
        let limit = limit.clamp(1, MAX_PAGE);
        // One more than fits says whether there is more.
        let mut entries = self.facts.membership_after(after, limit + 1);
        let room = limit + 1 - entries.len();
        let mut superseded = self.facts.superseded_after(superseded_after, room);
        let more = entries.len() + superseded.len() > limit;
        entries.truncate(limit);
        superseded.truncate(limit - entries.len());
        let logged = |entries: Vec<LogEntry>| {
            let with_device = |entry| self.with_device(entry);
            entries.into_iter().map(with_device).collect()
        };
        Ok(MembersPage {
            entries: logged(entries),
            superseded: logged(superseded),
            more,
        })
    }

    fn with_device(&self, entry: LogEntry) -> Logged {
        let device = match &entry.statement.change {
            identity::Change::Member { member, .. } => self
                .devices_of(&member.principal)
                .into_iter()
                .find_map(|device| device.certificate),
            _ => None,
        };
        Logged { entry, device }
    }

    /// The key that `entry` must be signed with, at its place beside the log:
    /// the first one its signer was given on the way there from the root.
    /// Every step goes to an earlier number, through entries that are kept,
    /// as far as the one in the log that they follow.
    fn key_beside(&self, entry: &LogEntry) -> Result<Option<PublicKey>, Refusal> {
        let signer = entry.statement.change.signer();
        let newest = self.facts.head().seq;
        let out_of_order = || Refusal::LogOutOfOrder { seq: newest };
        let mut key = None;
        let mut at = entry.statement.clone();
        loop {
            // The first entry is every log's.
            let before = at.seq.checked_sub(1).filter(|before| *before > 0);
            let before = before.ok_or_else(out_of_order)?;
            let ours = self.facts.hash_at(before);
            if ours == Some(at.prev) {
                // With no other in its place it is the log's next, and the
                // log is given it.
                if at.seq > newest {
                    return Err(out_of_order());
                }
                let known = signer.and_then(|signer| self.facts.person(signer));
                let known = known.filter(|person| person.came.is_some_and(|came| came <= before));
                return Ok(known.map(|person| person.member.person_key).or(key));
            }
            let kept = self.facts.superseded(&at.prev);
            let Some(kept) = kept.filter(|kept| kept.statement.seq == before) else {
                let conflict = |hash| Refusal::LogConflict(LogHead { seq: before, hash });
                return Err(ours.map_or_else(out_of_order, conflict));
            };
            at = kept.statement;
            if let identity::Change::Member { member, .. } = &at.change
                && Some(&member.principal) == signer
            {
                key = Some(member.person_key);
            }
        }
    }
}

impl Draft<'_> {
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
        let Some(head) = self.host.follows(entry)? else {
            return Ok(());
        };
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
        let Some(head) = self.host.follows(entry)? else {
            return Ok(());
        };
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
        match &entry.statement.change {
            identity::Change::Member { member, .. } => self.take_back(member, entry, device)?,
            identity::Change::Removal { departed, .. } | identity::Change::Leave { departed } => {
                self.take_out(departed, entry)?;
            }
            identity::Change::Unknown => return Err(Refusal::Unsupported),
        }
        Ok(Reply::Done)
    }

    /// Keeps an entry beside the log, from any member: their app had it in
    /// its log, and this one went on without it. Whoever reads the log learns
    /// from it who had gone, and checks older messages with it. Whether its
    /// signer could do what it says is theirs to judge, not the host's.
    pub(super) fn keep_superseded(
        &mut self,
        actor: &Actor,
        entry: &LogEntry,
    ) -> Result<Reply, Refusal> {
        let host = self.host;
        self.allow(actor, action::MEMBERSHIP_EXTEND, &host.organization_ref())?;
        let hash = entry.hash(host.organization).ok_or(Refusal::Unsupported)?;
        let in_log = host.facts.hash_at(entry.statement.seq) == Some(hash);
        if in_log || host.facts.superseded(&hash).is_some() {
            return Ok(Reply::Done);
        }
        let key = host.key_beside(entry)?;
        if !key.is_some_and(|key| entry.holds(host.organization, &key, host.keys)) {
            let name = called(&entry.statement.change);
            return Err(Refusal::InvalidSignature(name.into()));
        }
        self.admitted(&self.superseded_gate(&ORGANIZATION_SUPERSEDED), 1)?;
        self.changes.push(Change::Supersede {
            entry: Box::new(entry.clone()),
            hash,
        });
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
        if self.host.follows(entry)?.is_none() {
            return Ok(());
        }
        let facts = self.host.facts;
        let called = facts.person_called(&member.handle);
        let mut theirs = vec![(
            called.filter(|holder| holder != &member.principal),
            Refusal::InvalidEntry("already_in".into()),
        )];
        // Whoever waited here when the copy was made is on record already.
        let waited = facts.person_record(&member.principal);
        let arrival = if waited.is_some_and(|person| &person.member() == member) {
            None
        } else {
            let certificate = self.their_device(member, device)?;
            let device = certificate.statement.clone();
            let known = facts.principal(&member.principal);
            let on_record = facts.device_record(&device.device);
            theirs.extend(
                [
                    known.map(|_| member.principal.clone()),
                    on_record.map(|device| device.principal),
                    facts.key_holder(&member.person_key),
                    facts.key_holder(&device.device_key),
                ]
                .map(|holder| (holder, Refusal::KeyInUse)),
            );
            Some(Arrival {
                member: member.clone(),
                device,
                waits_until_ms: self.context.now_ms,
                certificate: Some(certificate.clone()),
                join: None,
            })
        };
        self.make_way(theirs)?;
        if let Some(arrival) = arrival {
            self.put_on_record(arrival);
        }
        self.let_in(&member.principal, &member.role, entry)
    }

    /// The device a member certified, when it is one that a join would have
    /// taken too. The log says nothing of devices.
    fn their_device<'a>(
        &self,
        member: &Member,
        device: Option<&'a DeviceCertificate>,
    ) -> Result<&'a DeviceCertificate, Refusal> {
        let certificate = device
            .filter(|device| {
                device.statement.principal == member.principal
                    && device.holds(self.host.organization, &member.person_key, self.host.keys)
            })
            .ok_or(Refusal::InvalidSignature("device_certificate".into()))?;
        let device = &certificate.statement;
        if device.device_key == member.person_key {
            return Err(Refusal::KeyInUse);
        }
        if !device.device.as_str().starts_with(MEMBER_DEVICE) {
            return Err(Refusal::Unsupported);
        }
        check_kind(&device.device_kind)?;
        Ok(certificate)
    }

    /// Gives a member what the log says is theirs. Whoever has it and only
    /// waits gives way and is forgotten: nobody proved yet that a key they
    /// showed is their own, so waiting with it must keep no one out. What
    /// another member has is refused, for the reason beside it.
    fn make_way(&mut self, theirs: Vec<(Option<PrincipalId>, Refusal)>) -> Result<(), Refusal> {
        let facts = self.host.facts;
        let mut waiting = BTreeSet::new();
        for (holder, refusal) in theirs {
            let Some(holder) = holder else { continue };
            let person = facts.person_record(&holder);
            if !person.is_some_and(|person| person.came.is_none()) {
                return Err(refusal);
            }
            waiting.insert(holder);
        }
        for holder in waiting {
            self.disconnect(&holder);
            self.changes.push(Change::Forget(holder));
        }
        Ok(())
    }
}
