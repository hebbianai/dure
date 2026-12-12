//! The membership log: who is in an organization and who its owners are, as
//! one numbered list of signed entries.
//!
//! Each entry names the hash of the one before it, so nobody can be shown a
//! later entry without the earlier ones. An entry that does not fit there, or
//! that its signer did not sign, ends the log. One that fits and whose signer
//! had no authority for it is passed over: it changes nothing, and the log
//! goes on. `Trust` has both rules.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize};

use super::hex::hex_bytes;
use super::input::Purpose;
use super::statement::{Signed, Statement};
use super::verify::{Broken, Trust};
use super::{IdentityKeys, PublicKey, SigningInput};
use crate::conversation::MAX_NAME_BYTES;
use crate::id::{Handle, OrgId, PrincipalId, RoleName};
use crate::names::role;

hex_bytes!(
    /// The hash of one entry of the log.
    EntryHash,
    32
);

/// A place in the log: the number of an entry, and its hash.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub struct LogHead {
    pub seq: u64,
    pub hash: EntryHash,
}

impl LogHead {
    /// Where a log begins: what the first entry follows.
    pub const START: Self = Self {
        seq: 0,
        hash: EntryHash::new([0; 32]),
    };
}

/// One entry of the log, signed.
pub type LogEntry = Signed<Entry>;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Entry {
    /// Its number: one more than the entry before it, from one.
    pub seq: u64,
    /// The hash of the entry before it.
    pub prev: EntryHash,
    /// A change that cannot be read is one this build does not know: it
    /// ends the log there, and not the reading of what came before it.
    #[serde(flatten, deserialize_with = "change_or_unknown")]
    pub change: Change,
}

fn change_or_unknown<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Change, D::Error> {
    let document = serde_json::Value::deserialize(deserializer)?;
    Ok(Change::deserialize(document).unwrap_or(Change::Unknown))
}

/// What an entry changes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "entry", rename_all = "snake_case")]
pub enum Change {
    /// An owner lets someone in: the person's member certificate. The first
    /// entry is the creator's certificate of themselves.
    Member {
        by: PrincipalId,
        #[serde(flatten)]
        member: Member,
    },
    /// An owner takes someone else out.
    Removal {
        by: PrincipalId,
        #[serde(flatten)]
        departed: Departed,
    },
    /// Someone leaves.
    Leave {
        #[serde(flatten)]
        departed: Departed,
    },
    /// A change this build does not know. The log ends before it.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub principal: PrincipalId,
    pub person_key: PublicKey,
    pub role: RoleName,
    pub handle: Handle,
    pub display_name: String,
}

impl Member {
    pub fn person(&self) -> PersonRef {
        PersonRef {
            principal: self.principal.clone(),
            person_key: self.person_key,
        }
    }

    pub fn is_owner(&self) -> bool {
        self.role.as_str() == role::ORGANIZATION_OWNER
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Departed {
    pub principal: PrincipalId,
    pub person_key: PublicKey,
    /// The signer's clock, for showing. It decides nothing.
    pub at_ms: u64,
}

impl Departed {
    pub fn person(&self) -> PersonRef {
        PersonRef {
            principal: self.principal.clone(),
            person_key: self.person_key,
        }
    }
}

impl Change {
    /// Who signs it.
    pub fn signer(&self) -> Option<&PrincipalId> {
        match self {
            Self::Member { by, .. } | Self::Removal { by, .. } => Some(by),
            Self::Leave { departed } => Some(&departed.principal),
            Self::Unknown => None,
        }
    }

    /// Whether the name it gives is longer than someone who joins may have.
    /// No host takes such an entry, in its log or beside it, and no reader
    /// does: an entry is kept, and copied, for as long as its log is read.
    /// Everything else in it has a bound by its type.
    pub(crate) fn is_too_long(&self) -> bool {
        match self {
            Self::Member { member, .. } => member.display_name.len() > MAX_NAME_BYTES,
            Self::Removal { .. } | Self::Leave { .. } | Self::Unknown => false,
        }
    }
}

impl Statement for Entry {
    fn signing_input(&self, organization: &OrgId) -> Option<SigningInput> {
        let start = |purpose| {
            SigningInput::new(purpose)
                .text(organization.as_str())
                .number(self.seq)
                .bytes(self.prev.as_bytes())
        };
        let gone = |input: SigningInput, departed: &Departed| {
            input
                .text(departed.principal.as_str())
                .bytes(departed.person_key.as_bytes())
                .number(departed.at_ms)
        };
        Some(match &self.change {
            Change::Member { by, member } => start(Purpose::Member)
                .text(by.as_str())
                .text(member.principal.as_str())
                .bytes(member.person_key.as_bytes())
                .text(member.role.as_str())
                .text(member.handle.as_str())
                .text(&member.display_name),
            Change::Removal { by, departed } => {
                gone(start(Purpose::Removal).text(by.as_str()), departed)
            }
            Change::Leave { departed } => gone(start(Purpose::Leave), departed),
            Change::Unknown => return None,
        })
    }
}

impl LogEntry {
    /// The hash the next entry names. It covers the signature too, so it
    /// names one signed entry and not only what one says.
    pub fn hash(&self, organization: &OrgId) -> Option<EntryHash> {
        let input = self.statement.signing_input(organization)?;
        let entry = SigningInput::new(Purpose::LogEntry)
            .bytes(input.as_bytes())
            .bytes(self.signature.as_bytes());
        Some(EntryHash::new(entry.digest()))
    }
}

/// How someone went, with the entry that says so.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Gone {
    /// An owner took them out.
    Removed {
        seq: u64,
    },
    Left {
        seq: u64,
    },
}

impl Gone {
    pub fn seq(self) -> u64 {
        match self {
            Self::Removed { seq } | Self::Left { seq } => seq,
        }
    }
}

/// A person as the log has them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoggedPerson {
    /// What the first certificate that names them says. Their key is the one
    /// it gives, also when it was passed over and let nobody in.
    pub member: Member,
    /// The entry that let them in, when one did.
    pub came: Option<u64>,
    pub gone: Option<Gone>,
}

impl LoggedPerson {
    /// Whether the log has them as in at its newest entry.
    pub fn is_in(&self) -> bool {
        self.came.is_some() && self.gone.is_none()
    }

    /// Whether they were in once entry `seq` was the newest.
    pub fn was_in_at(&self, seq: u64) -> bool {
        self.came.is_some_and(|came| came <= seq) && self.gone.is_none_or(|gone| seq < gone.seq())
    }
}

/// A person by their id and their person key together. The host assigns ids,
/// and on two logs it can give one to two people.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PersonRef {
    pub principal: PrincipalId,
    pub person_key: PublicKey,
}

/// What an app has seen of an organization's membership, in every log it ever
/// read. It stays true whatever log a host shows later, so the app keeps it
/// for as long as it keeps the workspace.
///
/// Two of these are never put together. An entry counts by what the app had
/// seen when it read it: what someone signed after they went may have taken
/// effect for a reader that did not know yet, and would count for the whole
/// app then. An app that finds another one kept than it began with reads its
/// log again with that one ([`MembershipLog::read_by`]), and then what is
/// beside it ([`MembershipLog::read_beside`]), and keeps what comes of both.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Seen {
    /// Every entry that took effect.
    took_effect: BTreeSet<EntryHash>,
    /// Every entry that was passed over in some log.
    passed_over: BTreeSet<EntryHash>,
    /// The key of everyone else who went. A person is their key: on two logs
    /// a host can give one id to two people.
    gone: BTreeSet<PublicKey>,
    /// Everyone a certificate named, whether or not it took effect.
    named: BTreeSet<PersonRef>,
}

impl Seen {
    /// Whether any log the app read named this id or this key. An owner's app
    /// lets nobody in with either.
    pub fn named(&self, person: &PersonRef) -> bool {
        self.named.iter().any(|named| {
            named.principal == person.principal || named.person_key == person.person_key
        })
    }

    /// Whether any log the app read named this id, whatever key it came
    /// with. Someone the app saw named is a person to it from then on: a host
    /// that serves a shorter log makes nobody's message an agent's.
    pub fn names(&self, principal: &PrincipalId) -> bool {
        self.named.iter().any(|named| &named.principal == principal)
    }

    /// The key of everyone else the app saw go, in any log it read.
    pub fn gone(&self) -> impl Iterator<Item = &PublicKey> {
        self.gone.iter()
    }

    /// Whether any log the app read named this id or this key for someone
    /// else: with the other key, or with the other id.
    pub fn named_other_than(&self, person: &PersonRef) -> bool {
        self.named.iter().any(|named| {
            named != person
                && (named.principal == person.principal || named.person_key == person.person_key)
        })
    }
}

/// What the rules ask of a log. Each question is about one entry, person or
/// key, so a store answers it without reading the log whole.
pub trait Membership {
    /// The newest entry, or [`LogHead::START`].
    fn head(&self) -> LogHead;
    /// The hash of entry `seq`, when the log has it.
    fn hash_at(&self, seq: u64) -> Option<EntryHash>;
    /// Anyone a certificate in the log ever named, also when they have gone
    /// since. An id is never given twice, and a host that forgets one takes
    /// an entry that every app passes over.
    fn person(&self, principal: &PrincipalId) -> Option<LoggedPerson>;
    /// Whether this is the key of anyone the log ever named, also when they
    /// have gone since.
    fn key_was_given(&self, key: &PublicKey) -> bool;
    /// Whether an owner is in besides `person`.
    fn has_other_owner(&self, person: &PrincipalId) -> bool;
    /// Whether this is the key of whoever reads the log. A host is nobody.
    fn is_reader(&self, _key: &PublicKey) -> bool {
        false
    }
    /// Whether the reader saw this entry take effect before, in any log. A
    /// host remembers nothing of the kind: it goes by its log.
    fn saw_take_effect(&self, _entry: &EntryHash) -> bool {
        false
    }
    /// Whether the reader read this entry before, in any log.
    fn saw_entry(&self, _entry: &EntryHash) -> bool {
        false
    }
    /// Whether the reader saw the person with this key go, in any log. It
    /// never says so of the reader.
    fn saw_go(&self, _key: &PublicKey) -> bool {
        false
    }
}

/// A log that was read from its first entry, kept in memory: what an app
/// goes by, together with what it has seen.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MembershipLog {
    /// The key of whoever reads it.
    reader: Option<PublicKey>,
    /// The hash of every entry, in order.
    hashes: Vec<EntryHash>,
    people: BTreeMap<PrincipalId, LoggedPerson>,
    /// The entry that named each of them first.
    named_at: BTreeMap<PrincipalId, u64>,
    /// How many of its entries were passed over. A history beside the log counts
    /// only those that are beside it.
    passed_over: usize,
    seen: Seen,
    beside: Beside,
}

/// The entries beside a log that were read: those of other histories, which a
/// host keeps since it went back from them. Nobody's place comes from them.
/// They are part of the log they were read with, because what took effect among
/// them is right only with what was seen by then.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Beside {
    entries: BTreeMap<EntryHash, Other>,
    /// How many signatures were checked for them, also of one that did not hold.
    checked: usize,
    /// How much reading them has taken: an entry, or a person or an entry of a
    /// state that was made again for one, counts as one.
    work: usize,
}

/// One of them, and what came of it.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Other {
    follows: LogHead,
    change: Change,
    took_effect: bool,
}

/// How many entries of one log a reader passes over. The log does not hold at
/// the next one.
///
/// Anyone a log ever named can sign entries that hold and change nothing, also
/// after they went, and with them a host could make a log longer without end.
/// An honest host has none by its own rules. But once it went back, an owner
/// whom a reader saw go can be in again there, and that reader passes over
/// everything they and those they let in do. A reader who comes to the limit
/// that way follows this log no further, also once that owner is out again.
pub const MAX_PASSED_OVER: usize = 5_000;

// What is beside a log has a bound of its own, and never comes to this one.
const _: () = assert!(MAX_BESIDE <= MAX_PASSED_OVER);

/// What came of reading entries beside a log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub enum BesideRead {
    /// Each of them was read.
    All,
    /// Some were left out, and the others read: they are of a change this build
    /// does not know, or follow an entry it has not read. Someone may have gone
    /// there without the app knowing, and it says so to its person.
    Partly,
    /// There are more than an app reads, and it reads no more. It says so to its
    /// person as well.
    Bounded,
    /// This one does not hold, and none after it was read. A host checks each
    /// before it keeps it, so one that shows this misbehaves.
    DoesNotHold(LogHead),
}

/// How many entries beside a log are checked. A host keeps at most 500 for each
/// member who sent some, so ten members can fill it.
pub const MAX_BESIDE: usize = 5_000;

/// How much work reading them may take. One history after another in an
/// organization of a thousand people takes a tenth of it. A host that mixes
/// them up to keep an app busy gets no further.
const MAX_BESIDE_WORK: usize = 3_000_000;

impl MembershipLog {
    /// A log that the app of the person with the key `reader` is about to
    /// read, with what it has seen so far. Another log of the same
    /// organization, such as one a host went back to, is read from its
    /// beginning in the same way.
    pub fn read_by(reader: PublicKey, seen: Seen) -> Self {
        Self {
            reader: Some(reader),
            seen,
            ..Self::default()
        }
    }

    /// Reads on from the newest entry, past those it has. The first one that
    /// does not hold ends the log there: what came before it is kept.
    pub fn extend<'e>(
        &mut self,
        organization: &OrgId,
        root_key: &PublicKey,
        keys: &dyn IdentityKeys,
        entries: impl IntoIterator<Item = &'e LogEntry>,
    ) -> Result<(), Broken> {
        for entry in entries {
            match self.read_next(organization, root_key, keys, entry) {
                Ok(_) | Err(Broken::Held) => {}
                Err(broken) => return Err(broken),
            }
        }
        Ok(())
    }

    /// Reads one entry after the newest, and says whether it took effect.
    fn read_next(
        &mut self,
        organization: &OrgId,
        root_key: &PublicKey,
        keys: &dyn IdentityKeys,
        entry: &LogEntry,
    ) -> Result<bool, Broken> {
        let trust = Trust {
            organization,
            root_key,
            log: self,
            keys,
        };
        let head = trust.holds(entry)?;
        let takes_effect = trust.authority(entry).is_ok();
        if !takes_effect && self.passed_over >= MAX_PASSED_OVER {
            return Err(Broken::TooManyPassedOver);
        }
        self.add(head, &entry.statement.change, takes_effect);
        Ok(takes_effect)
    }

    /// Reads entries that a host keeps beside its log (contract 4.1, rule 5),
    /// each after the one it follows, as the host serves them. An app does
    /// this once it has read the log to its newest entry, a page after the
    /// other.
    ///
    /// They are read by the rules of any log, from where they leave this one,
    /// and with everything the app has seen. Whoever goes there has gone for
    /// this app from now on. Who is in, by this log, stays as it is.
    pub fn read_beside<'e>(
        &mut self,
        organization: &OrgId,
        root_key: &PublicKey,
        keys: &dyn IdentityKeys,
        superseded: impl IntoIterator<Item = &'e LogEntry>,
    ) -> BesideRead {
        let mut all = BesideRead::All;
        // The history that was read last. What comes next mostly goes on there.
        let mut last = Self::default();
        for entry in superseded {
            let Entry { seq, prev, change } = &entry.statement;
            let hash = entry.hash(organization);
            let held =
                |hash| self.beside.entries.contains_key(&hash) || self.hash_at(*seq) == Some(hash);
            if hash.is_some_and(held) {
                continue;
            }
            if self.beside.checked >= MAX_BESIDE || self.beside.work >= MAX_BESIDE_WORK {
                return BesideRead::Bounded;
            }
            self.beside.work += 1;
            let Some(hash) = hash else {
                all = BesideRead::Partly;
                continue;
            };
            let head = LogHead { seq: *seq, hash };
            let Some(before) = seq.checked_sub(1) else {
                return BesideRead::DoesNotHold(head);
            };
            let follows = LogHead {
                seq: before,
                hash: *prev,
            };
            if last.hashes.is_empty() || last.head() != follows {
                let Some(history) = self.replay(follows) else {
                    all = BesideRead::Partly;
                    continue;
                };
                self.beside.work += history.hashes.len() + self.people.len();
                last = history;
            }
            self.beside.checked += 1;
            std::mem::swap(&mut last.seen, &mut self.seen);
            let read = last.read_next(organization, root_key, keys, entry);
            std::mem::swap(&mut last.seen, &mut self.seen);
            let Ok(took_effect) = read else {
                return BesideRead::DoesNotHold(head);
            };
            let other = Other {
                follows,
                change: change.clone(),
                took_effect,
            };
            self.beside.entries.insert(hash, other);
        }
        all
    }

    /// The log as it stood when `head` was its newest entry, in this history or
    /// in one beside it. A message that names that entry is checked with it
    /// ([`Trust::message`]).
    pub fn history(&self, head: LogHead) -> Option<Self> {
        let seen = self.seen.clone();
        let history = self.replay(head)?;
        Some(Self { seen, ..history })
    }

    /// The same, without what the app has seen.
    fn replay(&self, head: LogHead) -> Option<Self> {
        let mut others = Vec::new();
        let mut at = head;
        while at != LogHead::START && self.hash_at(at.seq) != Some(at.hash) {
            let other = self.beside.entries.get(&at.hash);
            let other = other.filter(|other| other.follows.seq + 1 == at.seq)?;
            others.push((at, other));
            at = other.follows;
        }
        let stood = |seq: u64| seq <= at.seq;
        let named = self.named_at.iter().filter(|(_, seq)| stood(**seq));
        let named_at: BTreeMap<PrincipalId, u64> =
            named.map(|(id, seq)| (id.clone(), *seq)).collect();
        let people = self.people.iter();
        let people = people.filter(|(id, _)| named_at.contains_key(*id));
        let mut history = Self {
            reader: self.reader,
            hashes: self.hashes.iter().copied().take(at.seq as usize).collect(),
            people: people
                .map(|(id, person)| {
                    let gone = person.gone.filter(|gone| stood(gone.seq()));
                    let person = LoggedPerson {
                        gone,
                        ..person.clone()
                    };
                    (id.clone(), person)
                })
                .collect(),
            named_at,
            ..Self::default()
        };
        for (head, other) in others.into_iter().rev() {
            history.add(head, &other.change, other.took_effect);
        }
        history.seen = Seen::default();
        Some(history)
    }

    /// Everyone the log ever named.
    pub fn people(&self) -> impl Iterator<Item = &LoggedPerson> {
        self.people.values()
    }

    /// What the app has seen, this log included. It is kept with the log, and
    /// another log is read with it.
    pub fn seen(&self) -> &Seen {
        &self.seen
    }

    /// Takes `change` as the next entry, as if it were signed and took effect,
    /// to ask what may follow it. Only on a copy that is dropped after: the
    /// entry has no hash before it is signed, and one that names nothing
    /// stands in for it.
    pub(super) fn suppose(&mut self, change: &Change) {
        let seq = self.head().seq + 1;
        let hash = EntryHash::new([0xff; 32]);
        self.add(LogHead { seq, hash }, change, true);
    }

    fn add(&mut self, LogHead { seq, hash }: LogHead, change: &Change, takes_effect: bool) {
        self.hashes.push(hash);
        if let Change::Member { member, .. } = change {
            self.seen.named.insert(member.person());
            let id = member.principal.clone();
            self.named_at.entry(id).or_insert(seq);
            self.people
                .entry(member.principal.clone())
                .or_insert_with(|| LoggedPerson {
                    member: member.clone(),
                    came: takes_effect.then_some(seq),
                    gone: None,
                });
        }
        if !takes_effect {
            self.passed_over += 1;
            self.seen.passed_over.insert(hash);
            return;
        }
        self.seen.took_effect.insert(hash);
        let (departed, gone) = match change {
            Change::Removal { departed, .. } => (departed, Gone::Removed { seq }),
            Change::Leave { departed } => (departed, Gone::Left { seq }),
            Change::Member { .. } | Change::Unknown => return,
        };
        if let Some(person) = self.people.get_mut(&departed.principal) {
            person.gone = Some(gone);
        }
        // An app never counts its own person as gone by what it has seen.
        if !self.is_reader(&departed.person_key) {
            self.seen.gone.insert(departed.person_key);
        }
    }
}

impl Membership for MembershipLog {
    fn head(&self) -> LogHead {
        self.hashes.last().map_or(LogHead::START, |hash| LogHead {
            seq: self.hashes.len() as u64,
            hash: *hash,
        })
    }

    fn hash_at(&self, seq: u64) -> Option<EntryHash> {
        let place = usize::try_from(seq.checked_sub(1)?).ok()?;
        self.hashes.get(place).copied()
    }

    fn person(&self, principal: &PrincipalId) -> Option<LoggedPerson> {
        self.people.get(principal).cloned()
    }

    fn key_was_given(&self, key: &PublicKey) -> bool {
        self.people
            .values()
            .any(|person| &person.member.person_key == key)
    }

    fn has_other_owner(&self, person: &PrincipalId) -> bool {
        self.people.values().any(|other| {
            other.is_in() && other.member.is_owner() && &other.member.principal != person
        })
    }

    fn is_reader(&self, key: &PublicKey) -> bool {
        self.reader.as_ref() == Some(key)
    }

    fn saw_take_effect(&self, entry: &EntryHash) -> bool {
        self.seen.took_effect.contains(entry)
    }

    fn saw_entry(&self, entry: &EntryHash) -> bool {
        self.saw_take_effect(entry) || self.seen.passed_over.contains(entry)
    }

    fn saw_go(&self, key: &PublicKey) -> bool {
        self.seen.gone.contains(key)
    }
}
