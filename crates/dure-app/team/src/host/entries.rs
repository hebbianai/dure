//! The membership log at its host: taking the next entry, and reading it.
//!
//! Who is in an organization is what its owners signed, in one numbered list
//! that every app keeps and checks. The host adds to the list only what may
//! follow ([`Trust::next_entry`](crate::identity::Trust::next_entry)), and
//! makes what an entry says hold here in the same transition.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::decide::Draft;
use super::directory::check_kind;
use super::join::{GIVEN_ROLES, channels};
use super::page::{Filling, page_limit};
use super::{Change, Effect, Host, Refusal, Reply};
use crate::admission::MEMBER_SUPERSEDED;
use crate::id::{PrincipalId, RoleName};
use crate::identity::{
    self, Broken, Departed, DeviceCertificate, InvalidEntry, LogEntry, LogHead, MEMBER_DEVICE,
    Member, NoAuthority, PublicKey,
};
use crate::member::{Join, Person};
use crate::names::{action, role};
use crate::policy::{Actor, Context, Subject};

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

/// The most entries someone is told with that they are gone. They travel in a
/// refusal, which is smaller than an answer: 64 KiB, with the proof beside
/// them.
pub const MAX_REVOKED_ENTRIES: usize = 50;

/// What a signature on an entry is called when it does not hold.
fn called(change: &identity::Change) -> &'static str {
    match change {
        identity::Change::Removal { .. } => "removal",
        identity::Change::Leave { .. } => "leave",
        identity::Change::Member { .. } | identity::Change::Unknown => "member_certificate",
    }
}

fn too_long() -> Refusal {
    Refusal::InvalidName("too_long".into())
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
                Broken::TooLong => too_long(),
                // A host passes over none.
                Broken::UnknownChange | Broken::TooManyPassedOver => Refusal::Unsupported,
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

    /// The log after entry `after`, as far as the entry with which someone is
    /// gone. They check it as the next part of the log they follow. Nothing
    /// that came later is for them, and no one's device.
    pub(super) fn log_until(&self, gone: &LogEntry, after: u64, limit: usize) -> Vec<LogEntry> {
        let limit = limit.clamp(1, MAX_REVOKED_ENTRIES);
        let mut entries = self.facts.membership_after(after, limit);
        entries.retain(|entry| entry.statement.seq <= gone.statement.seq);
        entries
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
        let limit = page_limit(limit);
        // One more than fits says whether there is more.
        let entries = self.facts.membership_after(after, limit + 1);
        let room = limit + 1 - entries.len();
        let superseded = self.facts.superseded_after(superseded_after, room);
        let all = (entries.len(), superseded.len());
        let logged = |entries: Vec<LogEntry>| {
            let with_device = |entry| self.with_device(entry, context.now_ms);
            entries.into_iter().map(with_device)
        };
        // The log first, and what is kept beside it after all of the log.
        let mut filling = Filling::up_to(limit);
        let entries = filling.fill(logged(entries))?;
        let superseded = match entries.len() == all.0 {
            true => filling.fill(logged(superseded))?,
            false => Vec::new(),
        };
        Ok(MembersPage {
            more: entries.len() + superseded.len() < all.0 + all.1,
            entries,
            superseded,
        })
    }

    /// An entry with the device of whom it let in. A person is their key: an
    /// entry beside the log may name an id that is someone else's here, or of
    /// someone the log does not have, and then it comes alone.
    fn with_device(&self, entry: LogEntry, now_ms: i64) -> Logged {
        let device = match &entry.statement.change {
            identity::Change::Member { member, .. } => self
                .facts
                .person(&member.principal)
                .filter(|known| known.member.person() == member.person())
                .and_then(|_| {
                    let mut devices = self.devices_of(&member.principal, now_ms).into_iter();
                    devices.find_map(|device| device.certificate)
                }),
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
            let before = at.seq.checked_sub(1).ok_or_else(out_of_order)?;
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
        // Confirmation and a recovered log go through the same check. Entry
        // one seals the founder. Only entry two can ever admit a guest, so
        // removing them never opens their history to a replacement.
        if self.host.questions_owner().is_some()
            && head.seq != 1
            && (head.seq != 2 || as_role.as_str() != role::ORGANIZATION_MEMBER)
        {
            return Err(Refusal::InvalidEntry("member".into()));
        }
        self.record(entry, head);
        // A role of a newer build lets someone in, and gives them nothing in
        // this one.
        if !GIVEN_ROLES.contains(&as_role.as_str()) {
            return Ok(());
        }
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
        if entry.statement.change.is_too_long() {
            return Err(too_long());
        }
        // Any member can sign such entries. Nobody uses up what others may
        // send.
        self.admitted(
            &self.superseded_gate(&MEMBER_SUPERSEDED, &actor.principal),
            1,
        )?;
        self.changes.push(Change::Supersede {
            by: actor.principal.clone(),
            entry: Box::new(entry.clone()),
            hash,
        });
        Ok(Reply::Done)
    }

    /// Puts a member on record again whom only the log still has, on the
    /// device they certified. What conversations they were in is lost with
    /// the copy.
    ///
    /// Who is in is the log's to say. Whatever else the host has gives way to
    /// an entry that may follow, and whatever comes with the entry is taken or
    /// left out. Otherwise someone could keep the host from every entry after
    /// this one, a removal among them.
    fn take_back(
        &mut self,
        member: &Member,
        entry: &LogEntry,
        device: Option<&DeviceCertificate>,
    ) -> Result<(), Refusal> {
        let facts = self.host.facts;
        let comes_on = self.their_device(member, device);
        if self.host.follows(entry)?.is_none() {
            // Whoever sent it first may have sent it without their device.
            let person = facts.person(&member.principal);
            let has_none = facts
                .devices_of(&member.principal, self.context.now_ms, 1)
                .is_empty();
            if let Some((certificate, holder)) = comes_on
                && person.is_some_and(|person| person.is_in())
                && has_none
            {
                let waits = holder.iter().filter(|holder| self.only_waits(holder));
                self.forget(waits.cloned().collect());
                self.bring_device(certificate, holder.as_ref());
            }
            return Ok(());
        }
        let mut waiting = BTreeSet::new();
        let called = facts.person_called(&member.handle);
        if let Some(holder) = called.filter(|holder| holder != &member.principal) {
            if !self.only_waits(&holder) {
                return Err(Refusal::InvalidEntry("already_in".into()));
            }
            waiting.insert(holder);
        }
        let known = facts.person_record(&member.principal);
        // Whoever waited here when the copy was made is on record already.
        if let Some(person) = known.filter(|person| &person.member() == member) {
            self.forget(waiting);
            self.brought_nowhere(person);
            return self.let_in(&member.principal, &member.role, entry);
        }

        if facts.principal(&member.principal).is_some() {
            // The host gives every id, so no one can choose an agent's or an
            // invite's for a member.
            if !self.only_waits(&member.principal) {
                return Err(Refusal::KeyInUse);
            }
            waiting.insert(member.principal.clone());
        }
        let with_key = facts.key_holder(&member.person_key);
        waiting.extend(with_key.filter(|holder| self.only_waits(holder)));
        if let Some((_, Some(holder))) = &comes_on
            && self.only_waits(holder)
        {
            waiting.insert(holder.clone());
        }
        self.forget(waiting);
        self.put_on_record(member, self.context.now_ms, None);
        if let Some((certificate, holder)) = comes_on {
            self.bring_device(certificate, holder.as_ref());
        }
        self.let_in(&member.principal, &member.role, entry)
    }

    /// Whether `holder` is a person the log does not have.
    fn only_waits(&self, holder: &PrincipalId) -> bool {
        let person = self.host.facts.person_record(holder);
        person.is_some_and(|person| person.came.is_none())
    }

    /// Forgets people who wait with something that is a member's.
    fn forget(&mut self, waiting: BTreeSet<PrincipalId>) {
        for person in waiting {
            self.disconnect(&person);
            self.changes.push(Change::Forget(person));
        }
    }

    /// Keeps that someone who waited was let in without their channels, for
    /// the owner who confirms them again.
    fn brought_nowhere(&mut self, person: Person) {
        let Some(join) = person.join else { return };
        let Some(invite) = self.host.facts.invite(&join.invite) else {
            return;
        };
        self.changes.push(Change::SetJoin {
            principal: person.id,
            join: Box::new(Join {
                left_out: channels(&invite).into_iter().collect(),
                ..join
            }),
        });
    }

    /// Puts a member on the device they certified. Someone who is gone may
    /// still have a connection open under its id, which would be taken for
    /// the member's from now on.
    fn bring_device(&mut self, certificate: &DeviceCertificate, holder: Option<&PrincipalId>) {
        let device = certificate.statement.clone();
        if holder.is_some_and(|holder| !self.only_waits(holder)) {
            self.effects.push(Effect::CloseConnections {
                devices: vec![device.device.clone()],
            });
        }
        self.add_device(device, Some(certificate.clone()));
    }

    /// The device a member certified, when it is one that a join would have
    /// taken too, and who has its id on record without being in.
    ///
    /// The log says nothing of devices, and a certificate does not prove that
    /// what it names is its person's. The id is one device's, so it stays
    /// with whoever is in and has it. The key may be named by anyone: only
    /// whose it is can sign with it.
    fn their_device<'a>(
        &self,
        member: &Member,
        certificate: Option<&'a DeviceCertificate>,
    ) -> Option<(&'a DeviceCertificate, Option<PrincipalId>)> {
        let host = self.host;
        let certificate = certificate?;
        let device = &certificate.statement;
        let usable = device.principal == member.principal
            && certificate.holds(host.organization, &member.person_key, host.keys)
            && device.device_key != member.person_key
            && device.device.as_str().starts_with(MEMBER_DEVICE)
            && check_kind(&device.device_kind).is_ok();
        let on_record = host.facts.device_record(&device.device);
        let holder = on_record.map(|device| device.principal);
        let logged = holder.as_ref().and_then(|holder| host.facts.person(holder));
        let free = !logged.is_some_and(|person| person.is_in());
        (usable && free).then_some((certificate, holder))
    }
}
