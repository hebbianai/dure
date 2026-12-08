//! The membership log: who is in an organization and who its owners are, as
//! one numbered list of signed entries.
//!
//! Each entry names the hash of the one before it, so nobody can be shown a
//! later entry without the earlier ones. `Trust::next_entry` has the rules
//! for what may follow. A host asks it about one command, and an app about
//! every entry it reads.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer, Serialize};

use super::hex::hex_bytes;
use super::input::Purpose;
use super::statement::{Signed, Statement};
use super::verify::{InvalidEntry, Trust};
use super::{IdentityKeys, PublicKey, SigningInput};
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

/// A person as the log has them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoggedPerson {
    pub member: Member,
    /// The entry that let them in.
    pub came: u64,
    /// The entry that took them out, or with which they left.
    pub gone: Option<u64>,
}

impl LoggedPerson {
    pub fn is_in(&self) -> bool {
        self.gone.is_none()
    }

    /// Whether they were in once entry `seq` was the newest.
    pub fn was_in_at(&self, seq: u64) -> bool {
        self.came <= seq && self.gone.is_none_or(|gone| seq < gone)
    }
}

/// What the rules ask of a log. Each question is about one entry, person or
/// key, so a store answers it without reading the log whole.
pub trait Membership {
    /// The newest entry, or [`LogHead::START`].
    fn head(&self) -> LogHead;
    /// The hash of entry `seq`, when the log has it.
    fn hash_at(&self, seq: u64) -> Option<EntryHash>;
    /// Anyone an entry ever let in, also when they have gone since. An id
    /// is never given twice, and a log where one was ends there for every
    /// app.
    fn person(&self, principal: &PrincipalId) -> Option<LoggedPerson>;
    /// Whether any entry ever named this as someone's person key, also when
    /// they have gone since.
    fn key_was_given(&self, key: &PublicKey) -> bool;
    /// Whether an owner is in besides `person`.
    fn has_other_owner(&self, person: &PrincipalId) -> bool;
}

/// A log that was checked from its first entry, kept in memory: what an app
/// goes by.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MembershipLog {
    /// The hash of every entry, in order.
    hashes: Vec<EntryHash>,
    people: BTreeMap<PrincipalId, LoggedPerson>,
    keys: BTreeSet<PublicKey>,
}

impl MembershipLog {
    /// Reads on from the newest entry, past those it has. The first one that
    /// may not follow ends the log there: what came before it is kept.
    pub fn extend<'e>(
        &mut self,
        organization: &OrgId,
        root_key: &PublicKey,
        keys: &dyn IdentityKeys,
        entries: impl IntoIterator<Item = &'e LogEntry>,
    ) -> Result<(), InvalidEntry> {
        for entry in entries {
            let trust = Trust {
                organization,
                root_key,
                log: self,
                keys,
            };
            match trust.next_entry(entry) {
                Ok(head) => self.add(head, &entry.statement.change),
                Err(InvalidEntry::Held) => {}
                Err(invalid) => return Err(invalid),
            }
        }
        Ok(())
    }

    /// Everyone who was ever in, with when they came and went.
    pub fn people(&self) -> impl Iterator<Item = &LoggedPerson> {
        self.people.values()
    }

    fn add(&mut self, LogHead { seq, hash }: LogHead, change: &Change) {
        self.hashes.push(hash);
        match change {
            Change::Member { member, .. } => {
                self.keys.insert(member.person_key);
                let person = LoggedPerson {
                    member: member.clone(),
                    came: seq,
                    gone: None,
                };
                self.people.insert(member.principal.clone(), person);
            }
            Change::Removal { departed, .. } | Change::Leave { departed } => {
                if let Some(person) = self.people.get_mut(&departed.principal) {
                    person.gone = Some(seq);
                }
            }
            Change::Unknown => {}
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
        self.keys.contains(key)
    }

    fn has_other_owner(&self, person: &PrincipalId) -> bool {
        self.people.values().any(|other| {
            other.is_in() && other.member.is_owner() && &other.member.principal != person
        })
    }
}
