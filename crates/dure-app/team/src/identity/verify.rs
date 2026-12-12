//! What is believed in one organization, from its root key down.
//!
//! ```text
//! root key → membership log (who is in, with which key)
//!          → device certificate → message, edit or deletion
//! ```
//!
//! A host asks this before it stores something, and a member's app before it
//! shows anything under a member's name.

use super::certificate::{DeviceCertificate, InviteStatement};
use super::log::{
    Change, Departed, Entry, Gone, LogEntry, LogHead, LoggedPerson, Membership, PersonRef,
};
use super::signature::{MessageSignature, Written};
use super::{IdentityKeys, PublicKey};
use crate::id::{DeviceId, OrgId, PrincipalId};

/// What every check in one organization starts from.
#[derive(Clone, Copy)]
pub struct Trust<'a> {
    pub organization: &'a OrgId,
    /// The person key of whoever created the organization, as it was pinned
    /// when it was created or joined.
    pub root_key: &'a PublicKey,
    /// The log that was checked so far.
    pub log: &'a dyn Membership,
    pub keys: &'a dyn IdentityKeys,
}

/// Why an entry does not hold at the end of a log. A log that has it next
/// ends before it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Broken {
    /// The log has exactly this entry. Nothing is wrong with it.
    Held,
    /// Its number is not the one after `newest`. It is taken, because someone
    /// was faster or because this is where two histories part, or entries
    /// between are missing.
    OutOfOrder { newest: u64 },
    /// It follows another entry than the log has at that number, which is
    /// `ours`: it belongs to another history.
    OtherHistory { ours: LogHead },
    /// The first entry is not the creator's certificate of themselves.
    NotTheRoot,
    /// Whoever it says signed it did not, or the log never named them.
    Signature,
    /// A change this build does not know.
    UnknownChange,
    /// The name it gives is longer than any host takes.
    TooLong,
    /// The log has more entries that change nothing than a reader passes over
    /// ([`MAX_PASSED_OVER`](super::MAX_PASSED_OVER)). Only a reader finds this:
    /// a host takes none of them.
    TooManyPassedOver,
}

/// Why an entry that holds changes nothing. An honest host takes none of
/// these, and a reader passes over them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoAuthority {
    /// Whoever signed it is no owner at this point.
    NotAnOwner,
    /// The person id or the person key was already used.
    AlreadyIn,
    /// Nobody with this id and key is in at this point.
    NotIn,
    /// No owner would be left.
    LastOwner,
    /// An owner removes themselves. They leave instead.
    Themselves,
    /// The reader saw the signer go, or the person it lets in.
    SeenGone,
}

/// Why a host does not take an entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvalidEntry {
    Broken(Broken),
    NoAuthority(NoAuthority),
}

impl From<Broken> for InvalidEntry {
    fn from(broken: Broken) -> Self {
        Self::Broken(broken)
    }
}

impl From<NoAuthority> for InvalidEntry {
    fn from(missing: NoAuthority) -> Self {
        Self::NoAuthority(missing)
    }
}

/// The first thing that keeps a message from being its author's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unverified {
    /// Its author's app had seen a later membership change than this log
    /// has. The rest is not checked: read the log first.
    AheadOfLog,
    /// The log never had the author.
    UnknownAuthor,
    /// No device certificate of the author names the device.
    UnknownDevice,
    /// The author did not sign the device's certificate.
    Device,
    /// The message and its version contradict each other, or it stands in a
    /// channel of a visibility this build does not know.
    NoForm,
    /// The device did not sign this message as it stands.
    Signature,
    /// The author did sign it, with another entry at a place this log has.
    /// It may be one that the host's log lost when it went back. When it is
    /// in none that were set aside or superseded either, the host shows its
    /// members different membership.
    OtherHistory,
    /// The author was not in at the membership the message names.
    NotInThen,
}

impl Trust<'_> {
    /// Checks that a host may take `entry` as the next of its log, and says
    /// where the log then stands: it holds, and its signer has the authority.
    pub fn next_entry(&self, entry: &LogEntry) -> Result<LogHead, InvalidEntry> {
        let head = self.holds(entry)?;
        self.authority(entry)?;
        Ok(head)
    }

    /// Checks that `entry` holds as the next of the log: its number, the
    /// entry it follows and its signature. Where the log then stands.
    pub fn holds(&self, entry: &LogEntry) -> Result<LogHead, Broken> {
        let Entry { seq, prev, change } = &entry.statement;
        let newest = self.log.head();
        let out_of_order = Broken::OutOfOrder { newest: newest.seq };
        let before = seq.checked_sub(1).ok_or(out_of_order)?;
        let ours = self.entry_at(before).ok_or(out_of_order)?;
        if prev != &ours.hash {
            return Err(Broken::OtherHistory { ours });
        }
        let hash = entry.hash(self.organization);
        if before != newest.seq {
            let held = self.log.hash_at(*seq) == hash;
            return Err(if held { Broken::Held } else { out_of_order });
        }
        let hash = hash.ok_or(Broken::UnknownChange)?;
        if change.is_too_long() {
            return Err(Broken::TooLong);
        }
        let key = if newest == LogHead::START {
            self.founds(change)?;
            Some(*self.root_key)
        } else {
            let signer = change.signer().and_then(|signer| self.log.person(signer));
            signer.map(|signer| signer.member.person_key)
        };
        if !key.is_some_and(|key| entry.holds(self.organization, &key, self.keys)) {
            return Err(Broken::Signature);
        }
        Ok(LogHead { seq: *seq, hash })
    }

    /// The entry at a number of the log, or where it begins.
    fn entry_at(&self, seq: u64) -> Option<LogHead> {
        if seq == LogHead::START.seq {
            return Some(LogHead::START);
        }
        self.log.hash_at(seq).map(|hash| LogHead { seq, hash })
    }

    /// Whether whoever is to sign `change` may do it at this point of the log.
    /// An app asks this before it asks its person, so there is no entry yet:
    /// [`Trust::next_entry`] still has to take the one that is signed.
    pub fn may_change(&self, change: &Change) -> Result<(), InvalidEntry> {
        if self.log.head() == LogHead::START {
            return Ok(self.founds(change)?);
        }
        self.authority_in_the_log(change)?;
        if self.goes_against_what_was_seen(change) {
            return Err(NoAuthority::SeenGone.into());
        }
        Ok(())
    }

    /// The first entry: the creator's certificate of themselves.
    fn founds(&self, change: &Change) -> Result<(), Broken> {
        match change {
            Change::Member { by, member }
                if by == &member.principal
                    && &member.person_key == self.root_key
                    && member.is_owner() =>
            {
                Ok(())
            }
            _ => Err(Broken::NotTheRoot),
        }
    }

    /// Checks that an entry that holds ([`Trust::holds`]) takes effect: its
    /// signer may do this at this point of the log, and it does not go
    /// against what the reader has seen.
    pub fn authority(&self, entry: &LogEntry) -> Result<(), NoAuthority> {
        let change = &entry.statement.change;
        // The first entry is the root's, or it would not hold.
        if self.log.head() != LogHead::START {
            self.authority_in_the_log(change)?;
        }
        if !self.stands(entry) && self.goes_against_what_was_seen(change) {
            return Err(NoAuthority::SeenGone);
        }
        Ok(())
    }

    /// Whether an entry counts because it already took effect for the
    /// reader, though its signer went since. A removal of the reader does
    /// not: an app drops its keys on one, so it must count by itself each
    /// time.
    fn stands(&self, entry: &LogEntry) -> bool {
        let of_the_reader = match &entry.statement.change {
            Change::Removal { departed, .. } => self.log.is_reader(&departed.person_key),
            _ => false,
        };
        let hash = entry.hash(self.organization);
        hash.is_some_and(|hash| self.log.saw_take_effect(&hash)) && !of_the_reader
    }

    /// Whether someone the reader saw go signed it, or is let in by it. They
    /// sign nothing new and do not come back, under any id.
    fn goes_against_what_was_seen(&self, change: &Change) -> bool {
        let signer = change.signer().and_then(|signer| self.log.person(signer));
        let signed = signer.is_some_and(|signer| self.log.saw_go(&signer.member.person_key));
        let let_in = match change {
            Change::Member { member, .. } => self.log.saw_go(&member.person_key),
            _ => false,
        };
        signed || let_in
    }

    fn authority_in_the_log(&self, change: &Change) -> Result<(), NoAuthority> {
        match change {
            Change::Member { by, member } => {
                self.owner_at_this_point(by)?;
                let known = self.log.person(&member.principal).is_some();
                if known || self.log.key_was_given(&member.person_key) {
                    return Err(NoAuthority::AlreadyIn);
                }
            }
            Change::Removal { by, departed } => {
                self.owner_at_this_point(by)?;
                if by == &departed.principal {
                    return Err(NoAuthority::Themselves);
                }
                self.in_at_this_point(departed)?;
            }
            Change::Leave { departed } => {
                let person = self.in_at_this_point(departed)?;
                let last = !self.log.has_other_owner(&departed.principal);
                if person.member.is_owner() && last {
                    return Err(NoAuthority::LastOwner);
                }
            }
            // It does not hold, so nobody asks.
            Change::Unknown => return Err(NoAuthority::NotAnOwner),
        }
        Ok(())
    }

    fn owner_at_this_point(&self, principal: &PrincipalId) -> Result<LoggedPerson, NoAuthority> {
        self.log
            .person(principal)
            .filter(|person| person.is_in() && person.member.is_owner())
            .ok_or(NoAuthority::NotAnOwner)
    }

    /// The person an entry says is gone, when they are in with that key.
    fn in_at_this_point(&self, departed: &Departed) -> Result<LoggedPerson, NoAuthority> {
        self.log
            .person(&departed.principal)
            .filter(|person| person.is_in() && person.member.person_key == departed.person_key)
            .ok_or(NoAuthority::NotIn)
    }

    /// Whether someone is in now, as this reader has it: the log has them as
    /// in, and the reader never saw them go. It is about whoever has this id
    /// in the log. An app that asks about its own person first compares the
    /// key that the log gives them.
    pub fn is_in(&self, principal: &PrincipalId) -> bool {
        self.log
            .person(principal)
            .is_some_and(|person| person.is_in() && !self.log.saw_go(&person.member.person_key))
    }

    /// The person key of `principal`, while they are in as an owner.
    fn owner_key(&self, principal: &PrincipalId) -> Option<PublicKey> {
        let owner = self.owner_at_this_point(principal).ok()?;
        self.is_in(principal).then_some(owner.member.person_key)
    }

    /// Whether an owner made this invite.
    pub fn invite(&self, invite: &InviteStatement) -> bool {
        self.owner_key(&invite.statement.by)
            .is_some_and(|key| invite.holds(self.organization, &key, self.keys))
    }

    /// Whether an owner took `person` out, in the log itself.
    ///
    /// An app drops its keys when this or [`Trust::proves_removal`] says so
    /// of its own person, and when its own leave was taken. Nothing else a
    /// host shows makes it do that: not a leave it once signed, and not the
    /// removal of someone else whom the host gave the same id.
    ///
    /// It asks this only of the log it follows, never of one that was set
    /// aside or superseded, and acts on it in the reading that shows it: if
    /// the owner goes later, another reading passes over her removal. So it
    /// drops its keys, or records that it has to, no later than it saves what
    /// this reading has seen.
    pub fn was_removed(&self, person: &PersonRef) -> bool {
        self.log.person(&person.principal).is_some_and(|logged| {
            &logged.member.person() == person && matches!(logged.gone, Some(Gone::Removed { .. }))
        })
    }

    /// Whether `proof`, an entry from beyond the log, is by itself the removal
    /// of `person`: it follows the newest entry, and someone who is an owner
    /// for this reader signed it.
    ///
    /// One that follows anything else proves nothing by itself. Entries may be
    /// missing between, the host may have gone back and the removal belong to
    /// the log it has now, or it was superseded. The app then reads the log
    /// from its first entry and asks [`Trust::was_removed`]. An entry that the
    /// app already read belongs to a log that was set aside or superseded, and
    /// proves nothing either.
    pub fn proves_removal(&self, person: &PersonRef, proof: &LogEntry) -> bool {
        let Entry { seq, prev, change } = &proof.statement;
        let Change::Removal { by, departed } = change else {
            return false;
        };
        let newest = self.log.head();
        let follows = seq.checked_sub(1) == Some(newest.seq) && prev == &newest.hash;
        &departed.person() == person
            && by != &person.principal
            && follows
            && !proof
                .hash(self.organization)
                .is_some_and(|hash| self.log.saw_entry(&hash))
            && self
                .owner_key(by)
                .is_some_and(|key| proof.holds(self.organization, &key, self.keys))
    }

    /// Checks a message as it now stands, and says whose it is. `devices` are
    /// certificates of its author's devices, and may be among others.
    ///
    /// The author is an id and a key. On another log a host can give the id,
    /// and with it the name of a message, to someone else. So whoever holds a
    /// message takes an edit or a deletion of it only from the same author.
    ///
    /// It is about what the author signed, so a message from before they
    /// went stays theirs. A host that is asked to take one checks besides
    /// that its author is in now.
    pub fn message(
        &self,
        devices: &[DeviceCertificate],
        written: &Written<'_>,
        signature: &MessageSignature,
    ) -> Result<PersonRef, Unverified> {
        if written.head.seq > self.log.head().seq {
            return Err(Unverified::AheadOfLog);
        }
        let author = self
            .log
            .person(&written.name.principal)
            .ok_or(Unverified::UnknownAuthor)?;

        // The device that posted it is the author's too, so nobody edits a
        // message into being theirs.
        let posted_with = self.device_key(&author, devices, &written.name.device)?;
        let key = if signature.version.by == written.name.device {
            posted_with
        } else {
            self.device_key(&author, devices, &signature.version.by)?
        };
        let input = written
            .signing_input(self.organization, &signature.version)
            .ok_or(Unverified::NoForm)?;
        if !self.keys.verify(key, &input, &signature.value) {
            return Err(Unverified::Signature);
        }

        if self.log.hash_at(written.head.seq) != Some(written.head.hash) {
            return Err(Unverified::OtherHistory);
        }
        if !author.was_in_at(written.head.seq) {
            return Err(Unverified::NotInThen);
        }
        Ok(author.member.person())
    }

    /// The key of `device`, when `person` certified it as theirs. A host may
    /// give two people's devices one id, and on two logs two people one id as
    /// well, so it is the person's signature that decides.
    fn device_key<'d>(
        &self,
        person: &LoggedPerson,
        devices: &'d [DeviceCertificate],
        device: &DeviceId,
    ) -> Result<&'d PublicKey, Unverified> {
        let mut named = devices
            .iter()
            .filter(|certificate| {
                let certified = &certificate.statement;
                certified.principal == person.member.principal && &certified.device == device
            })
            .peekable();
        named.peek().ok_or(Unverified::UnknownDevice)?;
        let key = &person.member.person_key;
        named
            .find(|certificate| certificate.holds(self.organization, key, self.keys))
            .map(|certificate| &certificate.statement.device_key)
            .ok_or(Unverified::Device)
    }
}
