//! What an app does when its host went back to an older copy of the
//! membership log (contract 4.1, rules 3 and 4).
//!
//! A host whose log is the app's, shorter, lost its newest entries: the app
//! sends them back, and they prove themselves. A host with another entry at a
//! number the app holds took another history there: the app follows it, sets
//! its own entries from that number aside and keeps them, and its person may
//! sign again what she herself had signed among them. Nobody signs again what
//! someone else signed, a leave included, and nothing beside a log is signed
//! again: what someone else's key signed would count for apps that saw that
//! person go, once an owner they trust had signed it in her own name (the
//! lead's ruling of 2026-12-13 on #1402). Other people's lost changes are
//! only told.

use super::log::{
    BesideRead, Change, Departed, Gone, LogEntry, LoggedPerson, Member, Membership, MembershipLog,
    PersonRef, Seen,
};
use super::verify::{Broken, InvalidEntry, NoAuthority, Trust};
use super::{IdentityKeys, PublicKey};
use crate::id::{OrgId, PrincipalId};
use std::collections::{BTreeMap, BTreeSet};

/// The logs an app compares when its host's log differs from its own.
#[derive(Clone, Copy)]
pub struct Logs<'a> {
    /// The log the app kept, from its first entry.
    pub ours: &'a [LogEntry],
    /// The host's log, from its first entry.
    pub theirs: &'a [LogEntry],
    /// What the host keeps beside its log (rule 5), read after it.
    pub beside: &'a [LogEntry],
}

/// Who compares them, and what they know besides.
#[derive(Clone, Copy)]
pub struct Reader<'a> {
    pub organization: &'a OrgId,
    pub root_key: &'a PublicKey,
    pub keys: &'a dyn IdentityKeys,
    /// The app's own person.
    pub me: &'a PersonRef,
    /// What the app has seen, as its record keeps it.
    pub seen: &'a Seen,
    /// Whether this person's device may attest with presence, which an owner
    /// needs (4.7 rule 2). The app answers from the device certificate kept
    /// with the person's certificate, and `false` when it has none: an owner
    /// is never signed for a device not known to attest, though the way back
    /// may then say a new invite where signing would have worked.
    pub may_attest: &'a dyn Fn(&Member) -> bool,
}

/// What a host's log is to the app's.
#[derive(Debug)]
pub enum WentBack {
    /// It has every entry of the app's, and maybe more. Nothing went back.
    No,
    /// It is the app's, shorter. The app sends these, in order, one a command
    /// with `extend_log` (rule 3). Nobody signs anything.
    Shorter(Vec<LogEntry>),
    /// It has another entry at a number the app holds (rule 4).
    Parted(Box<Parted>),
    /// It does not hold from the root key, or a reader would follow it no
    /// further. The app keeps its own log and says so.
    DoesNotHold(Broken),
    /// The app's own log does not read to its end with this build: an entry
    /// of a kind it does not know, perhaps from a newer build, or one that
    /// does not hold. Nothing is compared, and the app says so.
    OwnLogStops(Broken),
}

/// What the app does with a host that took another history.
#[derive(Debug)]
pub struct Parted {
    /// The first number at which the two logs differ.
    pub at: u64,
    /// The log the app follows from now on: the host's, read with everything
    /// the app has seen, and then what is beside it.
    pub followed: MembershipLog,
    /// The host's log as the host has it, taken by itself: what decides
    /// whether the host takes an entry.
    pub host: MembershipLog,
    /// How what is beside it was read. Unless all of it was, nothing is
    /// signed: someone may have gone there whom the app does not know of yet.
    pub beside: BesideRead,
    /// The app's entries from `at` on. It keeps them, and sends them in this
    /// order with `keep_superseded`.
    pub set_aside: Vec<SetAside>,
    /// What the app's person may sign again.
    pub again: Again,
    /// Other people's changes among the set-aside entries, for showing.
    pub lost: Vec<Lost>,
    /// Everyone the host's log has as in whom the app saw go, under whatever
    /// id: the host picks ids, and can bring someone back under another.
    pub returned: Vec<Returned>,
    /// Whether anyone the app counts as an owner is an owner on the host's
    /// log. If nobody is, nobody can sign anything there, and the workspace
    /// has to be made anew.
    pub owners_left: bool,
    /// The key of everyone the app's own log has as removed: of those the
    /// app saw go, the only ones it may remove again.
    removed: BTreeSet<PublicKey>,
}

/// One of the app's entries that the host's log lacks.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SetAside {
    pub entry: LogEntry,
    /// Whether it took effect for this app. What took effect stays seen.
    pub took_effect: bool,
}

/// What the app's person may sign again.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Again {
    /// These, as the next entries of the host's log in this order: removals
    /// first, then certificates, each as her log had them. And those of her
    /// own changes that cannot be signed again, with why.
    Sign {
        changes: Vec<Change>,
        cannot: Vec<(Change, Cannot)>,
    },
    /// She is no owner on the host's log, as the host has it or as the app
    /// reads it. `back`: how she comes back as her log had her, unless she
    /// stands there as it had her already.
    NotAnOwner { back: Option<WayBack> },
    /// Not everything beside the host's log was read.
    Unread,
}

/// How someone comes back as the app's log had them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WayBack {
    /// The owner who signed their certificate may sign it again.
    SignedBy(Member),
    /// Only a new invite brings them back: whoever signed it can't sign it
    /// again there, or the host's log gave their id, key or handle away.
    NewInvite,
}

/// Someone the host's log has as in whom the app saw go.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Returned {
    /// As the host's log has them: maybe under another id than the app saw.
    pub person: Member,
    /// How the app saw them go.
    pub went: Went,
    /// The app's person may remove them again herself ([`Reader::may_remove`]).
    /// Only someone the app saw removed: a leave is told only, so that a
    /// host can't get an owner to drop the workspace of someone whose leave
    /// it showed her alone.
    pub removable: bool,
}

/// How the app saw someone go.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Went {
    Removed,
    Left,
    /// In a log the app read and no longer holds.
    NotKnown,
}

/// Why one of her own changes cannot be signed again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cannot {
    /// The app saw this person go.
    SeenGone,
    /// The host's log, or a log the app read, gives their id or their key to
    /// someone else. They are invited anew.
    Taken,
    /// The host's log has this very person, by this id and key, but not as
    /// she signed them: in another role, under another handle or name, or
    /// out; or exactly as she signed them but not in by her reading, as when
    /// someone she saw go let them in. She is told; nothing is signed.
    UsedThere,
    /// The host's log gives their handle to someone else.
    HandleTaken,
    /// An owner's certificate for a device that cannot attest with presence.
    OwnerUnbound,
    /// The rules of 4.1 refuse it at that point of the host's log, or of the
    /// app's reading of it.
    NoAuthority(InvalidEntry),
}

/// A change someone else signed that the host's log lost, as the app had it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Lost {
    /// `by` removed `person`, whom the host's log has as in again.
    /// `removable`: the app's person may remove them again herself, with a
    /// removal under its own prompt ([`Reader::may_remove`]).
    Removal {
        by: Member,
        person: Member,
        removable: bool,
    },
    /// `by` let `person` in, and the app does not have them as in by its
    /// reading of the host's log. Whoever signed it may sign it again, once
    /// they are back themselves if they need to be, unless `anew`: the host's
    /// log, or a log the app read, gave their id, key or handle away, or
    /// nobody in the line of who signed whom can sign there, and only a new
    /// invite brings them back.
    Admission {
        by: Member,
        person: Member,
        anew: bool,
    },
    /// `person` left, and the host's log has them as in again. Told only: a
    /// leave its person gave up must never make their app drop anything.
    Leave { person: Member },
}

impl Reader<'_> {
    /// Compares the app's log with the host's. The app asks this when the
    /// host's log is shorter than its own, or differs from it at a number it
    /// holds; with any other host it gets [`WentBack::No`], unless its own log
    /// does not read to its end ([`WentBack::OwnLogStops`]).
    pub fn compare(&self, logs: Logs<'_>) -> WentBack {
        let Logs {
            ours,
            theirs,
            beside,
        } = logs;
        // The app's own log, read again: who signed what in it, and what took
        // effect. It held when the app followed it; what does not hold now is
        // not compared.
        let mut held = MembershipLog::read_by(self.me.person_key, self.seen.clone());
        if let Err(broken) = held.extend(self.organization, self.root_key, self.keys, ours) {
            return WentBack::OwnLogStops(broken);
        }
        // The host's log, read from what the app's own log shows it has seen:
        // a stop between two files never forgets a removal.
        let mut followed = MembershipLog::read_by(self.me.person_key, held.seen().clone());
        if let Err(broken) = followed.extend(self.organization, self.root_key, self.keys, theirs) {
            return WentBack::DoesNotHold(broken);
        }
        // As the host has it, and as an app that never saw anything reads it.
        let mut host = MembershipLog::default();
        if let Err(broken) = host.extend(self.organization, self.root_key, self.keys, theirs) {
            return WentBack::DoesNotHold(broken);
        }
        // The two logs as they were read, entry by entry: a list that repeats
        // an entry is read as the log it is.
        let (ours_head, theirs_head) = (held.head().seq, host.head().seq);
        let ours = in_order(self.organization, &held, ours);
        let parted =
            (1..=ours_head.min(theirs_head)).find(|seq| held.hash_at(*seq) != host.hash_at(*seq));
        let Some(at) = parted else {
            return match theirs_head < ours_head {
                true => WentBack::Shorter(
                    ours[as_index(theirs_head)..]
                        .iter()
                        .map(|entry| (*entry).clone())
                        .collect(),
                ),
                false => WentBack::No,
            };
        };
        let read_beside = followed.read_beside(self.organization, self.root_key, self.keys, beside);

        let set_aside: Vec<SetAside> = ours[as_index(at - 1)..]
            .iter()
            .map(|entry| SetAside {
                entry: (*entry).clone(),
                took_effect: entry
                    .hash(self.organization)
                    .is_some_and(|hash| held.saw_take_effect(&hash)),
            })
            .collect();
        // Signed with her key. Her id alone is not enough: a log can name it
        // with another key, and what that key signed is not hers. Her log
        // gives her id the key of the first certificate that names it.
        let hers = ours.iter().find_map(|entry| match &entry.statement.change {
            Change::Member { member, .. } if member.principal == self.me.principal => {
                Some(member.person_key)
            }
            _ => None,
        }) == Some(self.me.person_key);
        // Who signed each certificate, as her log had it: the first that
        // names each id.
        let mut signers = BTreeMap::new();
        for entry in &ours {
            if let Change::Member { by, member } = &entry.statement.change {
                let signed = (by.clone(), member.clone());
                signers.entry(member.principal.clone()).or_insert(signed);
            }
        }
        let removed: BTreeSet<PublicKey> = (held.people())
            .filter(|person| matches!(person.gone, Some(Gone::Removed { .. })))
            .map(|person| person.member.person_key)
            .collect();
        let mut compared = Compared {
            reader: self,
            host: &host,
            followed: &followed,
            held: &held,
            removed: &removed,
            hers,
            signers,
            returnable: BTreeMap::new(),
        };
        compared.returnable = compared.returnable(&ours);
        let again = if read_beside != BesideRead::All {
            Again::Unread
        } else if !owner_on_both(&host, &followed, self.me) {
            Again::NotAnOwner {
                back: compared.her_way_back(&ours),
            }
        } else {
            compared.again(&set_aside)
        };
        let lost = compared.lost(&set_aside);
        let returned = compared.returned();
        let owners_left = followed
            .people()
            .any(|person| owner_on_both(&host, &followed, &person.member.person()));
        WentBack::Parted(Box::new(Parted {
            at,
            followed,
            host,
            beside: read_beside,
            set_aside,
            again,
            lost,
            returned,
            owners_left,
            removed,
        }))
    }

    /// Whether the app's person may remove `person` after the host went back,
    /// as `parted` found it (contract 4.7 rule 3).
    ///
    /// Someone who is in by her reading is removed only by the ordinary rule,
    /// on her reading as on the host's log. Someone her app has seen go is
    /// removed only while the host's log, taken by itself, has them as in by
    /// the id the removal names and with the key her app saw go: the removal
    /// then changes nothing for her app, takes them out for everyone who
    /// follows the host's log, and reaches nobody else, whatever handle they
    /// hold. Anyone else is refused.
    pub fn may_remove(&self, parted: &Parted, person: &PersonRef) -> Result<(), Cannot> {
        let departed = Departed {
            principal: person.principal.clone(),
            person_key: person.person_key,
            at_ms: 0,
        };
        self.removes(&parted.host, &parted.followed, &parted.removed, &departed)
    }

    fn removes(
        &self,
        host: &MembershipLog,
        followed: &MembershipLog,
        removed: &BTreeSet<PublicKey>,
        departed: &Departed,
    ) -> Result<(), Cannot> {
        let refused = |why: NoAuthority| Cannot::NoAuthority(why.into());
        // An owner on both, by her id and her own key: a log can give her id
        // another key, and that owner is not her.
        if !owner_on_both(host, followed, self.me) {
            return Err(refused(NoAuthority::NotAnOwner));
        }
        let person = departed.person();
        let change = Change::Removal {
            by: self.me.principal.clone(),
            departed: departed.clone(),
        };
        // The host's own rule: they are in there with that id and key.
        self.trust(host)
            .may_change(&change)
            .map_err(Cannot::NoAuthority)?;
        // In by her reading: the ordinary rule, on her reading.
        if in_for_her(followed, &person) {
            return self
                .trust(followed)
                .may_change(&change)
                .map_err(Cannot::NoAuthority);
        }
        // Otherwise only someone her own log has as removed. A leave is told
        // only: a host must not get her to drop the workspace of someone
        // whose leave it showed her alone.
        if !removed.contains(&person.person_key) {
            return Err(refused(NoAuthority::NotIn));
        }
        Ok(())
    }

    fn trust<'l>(&'l self, log: &'l MembershipLog) -> Trust<'l> {
        Trust {
            organization: self.organization,
            root_key: self.root_key,
            log,
            keys: self.keys,
        }
    }
}

/// `entries` as `log` read them: one for each of its numbers, in order. A
/// repeat, or an entry past where the log ended, is left out.
fn in_order<'e>(
    organization: &OrgId,
    log: &MembershipLog,
    entries: &'e [LogEntry],
) -> Vec<&'e LogEntry> {
    let mut read: Vec<&LogEntry> = Vec::new();
    for entry in entries {
        let seq = entry.statement.seq;
        let next = read.len() as u64 + 1;
        if seq == next
            && entry
                .hash(organization)
                .is_some_and(|hash| log.hash_at(seq) == Some(hash))
        {
            read.push(entry);
        }
    }
    read
}

/// A log number as a place in a list of its entries.
fn as_index(seq: u64) -> usize {
    usize::try_from(seq).unwrap_or(usize::MAX)
}

/// Whether `person` is in by `log` with that key, and the app never saw them
/// go: in by its own reading.
fn in_for_her(log: &MembershipLog, person: &PersonRef) -> bool {
    in_with_key(log, person).is_some() && !log.saw_go(&person.person_key)
}

/// `person`, as `log` has them, if they are in there with that key.
fn in_with_key(log: &MembershipLog, person: &PersonRef) -> Option<LoggedPerson> {
    log.person(&person.principal)
        .filter(|logged| logged.is_in() && logged.member.person_key == person.person_key)
}

/// Whether `person` is an owner on the host's log, as the host has it and as
/// the app reads it.
fn owner_on_both(host: &MembershipLog, followed: &MembershipLog, person: &PersonRef) -> bool {
    let owner = |log: &MembershipLog| {
        in_with_key(log, person).is_some_and(|in_log| in_log.member.is_owner())
    };
    owner(host) && owner(followed) && !followed.saw_go(&person.person_key)
}

/// The logs one comparison reads.
struct Compared<'r, 'a> {
    reader: &'r Reader<'a>,
    /// The host's log as the host has it.
    host: &'r MembershipLog,
    /// The host's log as the app reads it.
    followed: &'r MembershipLog,
    /// The app's own log.
    held: &'r MembershipLog,
    /// Whether her log names her id with her own key.
    hers: bool,
    /// Who signed each certificate in her log, by the id it names: whoever
    /// signed it, and what it says.
    signers: BTreeMap<PrincipalId, (PrincipalId, Member)>,
    /// The key of everyone her own log has as removed.
    removed: &'r BTreeSet<PublicKey>,
    /// Whether each certificate in her log, by the id it names, can be
    /// signed again on the host's log.
    returnable: BTreeMap<PrincipalId, bool>,
}

impl Compared<'_, '_> {
    /// Her own changes that took effect for the app, in the order she signs
    /// them again: removals first, then certificates, each in log order.
    fn again(&self, set_aside: &[SetAside]) -> Again {
        let me = self.reader.me;
        let hers = self.hers;
        let own = set_aside
            .iter()
            .filter(|_| hers)
            .filter(|set| set.took_effect)
            .map(|set| &set.entry.statement.change)
            .filter(|change| change.signer() == Some(&me.principal));
        let removals = own
            .clone()
            .filter(|change| matches!(change, Change::Removal { .. }));
        let certificates = own.filter(|change| matches!(change, Change::Member { .. }));

        let mut changes = Vec::new();
        let mut cannot = Vec::new();
        // The logs as they will stand after each change she signs.
        let mut host = self.host.clone();
        let mut followed = self.followed.clone();
        for change in removals.chain(certificates) {
            let refused = match change {
                // Only while the host's log has them as in.
                Change::Removal { departed, .. } => {
                    if in_with_key(&host, &departed.person()).is_none() {
                        continue;
                    }
                    self.reader
                        .removes(&host, &followed, self.removed, departed)
                        .err()
                }
                Change::Member { member, .. } => match self.certificate(&host, &followed, member) {
                    Ok(None) => continue,
                    Ok(Some(())) => {
                        let on_host = self.reader.trust(&host).may_change(change);
                        let on_hers = self.reader.trust(&followed).may_change(change);
                        on_host.and(on_hers).err().map(Cannot::NoAuthority)
                    }
                    Err(why) => Some(why),
                },
                Change::Leave { .. } | Change::Unknown => continue,
            };
            match refused {
                Some(why) => cannot.push((change.clone(), why)),
                None => {
                    host.suppose(change);
                    followed.suppose(change);
                    changes.push(change.clone());
                }
            }
        }
        Again::Sign { changes, cannot }
    }

    /// Whether her certificate of `member` may be signed again: `None` when
    /// they stand on both as it has them already.
    fn certificate(
        &self,
        host: &MembershipLog,
        followed: &MembershipLog,
        member: &Member,
    ) -> Result<Option<()>, Cannot> {
        let person = member.person();
        if followed.saw_go(&member.person_key) {
            return Err(Cannot::SeenGone);
        }
        // This very person on the host's log: as she signed them, or used
        // there otherwise, which she has to hear.
        let there = host.person(&member.principal);
        if let Some(there) = there.filter(|there| there.member.person_key == member.person_key) {
            let standing =
                there.is_in() && &there.member == member && in_for_her(followed, &person);
            return if standing {
                Ok(None)
            } else {
                Err(Cannot::UsedThere)
            };
        }
        // The host's log names everyone it gave an id or a key to, and the app
        // read it: anyone else with either is someone the app saw named.
        if followed.seen().named_other_than(&person) {
            return Err(Cannot::Taken);
        }
        if host
            .people()
            .any(|other| other.member.handle == member.handle)
        {
            return Err(Cannot::HandleTaken);
        }
        if member.is_owner() && !(self.reader.may_attest)(member) {
            return Err(Cannot::OwnerUnbound);
        }
        Ok(Some(()))
    }

    /// Other people's changes that took effect for the app and that the
    /// host's log lost: nothing signed by someone the app saw go, and nothing
    /// that was only ever beside a log.
    fn lost(&self, set_aside: &[SetAside]) -> Vec<Lost> {
        let me = self.reader.me;
        let as_held = |person: &PersonRef| {
            self.held
                .person(&person.principal)
                .filter(|held| held.member.person_key == person.person_key)
                .map(|held| held.member)
        };
        let signer = |change: &Change| {
            let by = change.signer()?;
            let member = self.held.person(by)?.member;
            (!self.followed.saw_go(&member.person_key)).then_some(member)
        };
        // Her id with another key: whoever that is, it is not her.
        let not_her = |person: &PersonRef| {
            person.principal == me.principal && person.person_key != me.person_key
        };
        let mut lost = Vec::new();
        for set in set_aside.iter().filter(|set| set.took_effect) {
            let change = &set.entry.statement.change;
            // Hers, or signed under her id with another key: neither is told.
            if change.signer() == Some(&me.principal) {
                continue;
            }
            let found = match change {
                Change::Removal { departed, .. } => {
                    let person = departed.person();
                    match (signer(change), as_held(&person)) {
                        (Some(by), Some(member))
                            if in_with_key(self.host, &person).is_some() && !not_her(&person) =>
                        {
                            let removable = self.reader.removes(
                                self.host,
                                self.followed,
                                self.removed,
                                departed,
                            );
                            Some(Lost::Removal {
                                by,
                                person: member,
                                removable: removable.is_ok(),
                            })
                        }
                        _ => None,
                    }
                }
                // Not of someone the app saw go since: nothing was lost then.
                // Her own certificate is told: it says who can sign her back.
                Change::Member { member, .. } => {
                    let person = member.person();
                    let told = !in_for_her(self.followed, &person)
                        && !self.followed.saw_go(&member.person_key)
                        && !not_her(&person);
                    let anew = !self.returns(member);
                    signer(change).filter(|_| told).map(|by| Lost::Admission {
                        by,
                        person: member.clone(),
                        anew,
                    })
                }
                // Whoever leaves is gone by it, so it is told although the app
                // saw its signer go.
                Change::Leave { departed } => {
                    let person = departed.person();
                    in_with_key(self.host, &person)
                        .and(as_held(&person))
                        .map(|person| Lost::Leave { person })
                }
                Change::Unknown => None,
            };
            lost.extend(found);
        }
        lost
    }

    /// Whether the host's log, or a log the app read, gave `member`'s id, key
    /// or handle to anyone: then nobody can sign this certificate again
    /// there. The host's log names everyone it gave an id or a key to, and
    /// the app read it.
    fn given_away(&self, member: &Member) -> bool {
        self.host.key_was_given(&member.person_key)
            || self.followed.seen().named_other_than(&member.person())
            || (self.host.people()).any(|other| other.member.handle == member.handle)
    }

    /// Whether each certificate in her log can be signed again on the host's
    /// log, by the id it names: nothing of it was given away there, an
    /// owner's is for a device that may attest, and its signer either is an
    /// owner on both readings now, or is an owner off the host's log, never
    /// seen go, whose own certificate can be signed again in turn. Worked out
    /// once, in log order: whoever signs was let in before, so each answer
    /// rests on ones already known. The founder signed herself, and her
    /// certificate is always on the host's log.
    fn returnable(&self, ours: &[&LogEntry]) -> BTreeMap<PrincipalId, bool> {
        let mut returnable: BTreeMap<PrincipalId, bool> = BTreeMap::new();
        for entry in ours {
            let Change::Member { by, member } = &entry.statement.change else {
                continue;
            };
            if returnable.contains_key(&member.principal) {
                continue;
            }
            let attests = !member.is_owner() || (self.reader.may_attest)(member);
            let signer = self.signers.get(by).map(|(_, signer)| signer);
            let signs = signer.is_some_and(|signer| {
                owner_on_both(self.host, self.followed, &signer.person())
                    || (signer.is_owner()
                        && !self.followed.saw_go(&signer.person_key)
                        && returnable.get(&signer.principal) == Some(&true))
            });
            let back = !self.given_away(member) && attests && signs;
            returnable.insert(member.principal.clone(), back);
        }
        returnable
    }

    /// Whether `member`'s certificate can be signed again. Only the first
    /// certificate that names an id can take effect, so it is the one her
    /// log has for them.
    fn returns(&self, member: &Member) -> bool {
        self.returnable.get(&member.principal) == Some(&true)
    }

    /// How she comes back as her log had her: nothing when she stands on
    /// both as it had her.
    fn her_way_back(&self, ours: &[&LogEntry]) -> Option<WayBack> {
        let me = self.reader.me;
        // Her certificate, as her log had it: the first that names her id.
        let (by, mine) = ours
            .iter()
            .find_map(|entry| match &entry.statement.change {
                Change::Member { by, member } if member.principal == me.principal => {
                    Some((by, member))
                }
                _ => None,
            })?;
        let standing = self
            .host
            .person(&me.principal)
            .is_some_and(|there| there.is_in() && &there.member == mine)
            && in_for_her(self.followed, me);
        if standing {
            return None;
        }
        let returns = mine.person_key == me.person_key && self.returns(mine);
        match self.signers.get(by) {
            Some((_, signer)) if returns => Some(WayBack::SignedBy(signer.clone())),
            _ => Some(WayBack::NewInvite),
        }
    }

    /// Everyone the host's log has as in whom the app saw go.
    fn returned(&self) -> Vec<Returned> {
        self.host
            .people()
            .filter(|person| person.is_in() && self.followed.saw_go(&person.member.person_key))
            .map(|person| {
                let went = self.how_they_went(&person.member.person_key);
                let departed = Departed {
                    principal: person.member.principal.clone(),
                    person_key: person.member.person_key,
                    at_ms: 0,
                };
                let removable = went == Went::Removed
                    && self
                        .reader
                        .removes(self.host, self.followed, self.removed, &departed)
                        .is_ok();
                Returned {
                    person: person.member.clone(),
                    went,
                    removable,
                }
            })
            .collect()
    }

    /// How the app saw the person with `key` go, as its own log has it.
    fn how_they_went(&self, key: &PublicKey) -> Went {
        let gone = (self.held.people())
            .filter(|held| &held.member.person_key == key)
            .find_map(|held| held.gone);
        match gone {
            Some(Gone::Removed { .. }) => Went::Removed,
            Some(Gone::Left { .. }) => Went::Left,
            None => Went::NotKnown,
        }
    }
}
