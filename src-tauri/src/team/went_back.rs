//! A host that went back (contract D0 4.1 rules 4 and 5, 4.7 rule 3): what
//! the app decides from the log it kept and the host's, what it gives the
//! host back, and what it tells the person.
//!
//! A reading decides; nothing is sent while it reads. Sending runs on its
//! own clock ([`DeviceClient::send_back`]), outside the reading's lock, and
//! a later reading that decides anew stops whatever an older decision was
//! sending.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use dure_team::host::{Answer, Command, Query, Refusal};
use dure_team::id::{ClientId, KeystoreClass, OrgId, PrincipalId, RoleName};
use dure_team::identity::{
    Again, Cannot, Change, DeviceCertificate, EntryHash, LogEntry, LogHead, Logs, Lost, Member,
    Membership, MembershipLog, PersonRef, PublicKey, Reader, Seen, WayBack, WentBack,
};
use sha2::{Digest, Sha256};

use super::client::{ClientError, DeviceClient, Failed};
use super::kept_log::KeptLog;
use super::keys::OrganizationKeys;
use super::lock;
use super::membership::{certifies, let_in};
use super::presence::restorable;
use super::record::Kept;

/// The most entries one turn of sending gives the host. The next turn comes
/// after a reading.
pub(super) const MAX_SEND: usize = 50;

/// How far apart apps that decide at once begin sending.
const START_SPREAD: Duration = if cfg!(test) {
    Duration::from_secs(1)
} else {
    Duration::from_secs(30)
};

/// What the app tells the person about a host that went back: the native
/// side of the notice.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Restored {
    /// The log this app kept does not reach the newest entry it followed:
    /// what the host lost can't be told.
    pub cannot_tell: bool,
    /// What the host lost that someone signed, as this app had it.
    pub lost: Vec<LostRow>,
    /// This app gives the host back what it lost, entry by entry.
    pub sending: bool,
    /// The host keeps no more of what this app set aside beside its log: it
    /// limits how many each member gives it.
    pub set_aside_refused: bool,
    /// What the app's person may sign again of their own changes the host
    /// lost (PR 4 of #1402). For showing: the command works it out again.
    pub own: Option<OwnAgain>,
    /// Nobody this app counts as an owner is an owner on the host's log: the
    /// workspace has to be made anew.
    pub no_owner_left: bool,
}

/// What the app's person may sign again of their own changes, as the window
/// shows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OwnAgain {
    /// These, as they will be signed, removals first; and those that can't
    /// be, with why.
    Sign {
        changes: Vec<OwnChange>,
        cannot: Vec<(OwnChange, CannotWhy)>,
    },
    /// The person is no owner on the host's log. `back`: how they come back
    /// as this app's log had them, unless they stand there so already.
    NotAnOwner { back: Option<Back> },
    /// Not everything beside the host's log was read: nothing can be signed
    /// yet.
    Unread,
}

/// One of the person's own changes the host lost.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnChange {
    pub kind: OwnKind,
    pub person: Named,
    /// The role an admission gives, as the log names it.
    pub role: Option<RoleName>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OwnKind {
    Removal,
    Admission,
}

/// Why one of the person's own changes can't be signed again.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CannotWhy {
    /// This app saw that person go.
    SeenGone,
    /// Their id or key is someone else's there: they are invited anew.
    Taken,
    /// The host's log has them, but not as the person signed them.
    UsedThere,
    /// Their handle is someone else's there.
    HandleTaken,
    /// An owner's certificate for a device that can't confirm it's them.
    OwnerUnbound,
    /// The membership rules don't allow it there.
    NotAllowed,
    /// An admission to a role this build has no words for: nobody is asked
    /// to sign it.
    UnknownRole,
}

/// How someone comes back as this app's log had them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Back {
    /// The owner who signed their certificate signs it again.
    SignedBy(Named),
    /// Only a new invite brings them back.
    NewInvite,
}

impl OwnAgain {
    /// Nothing of the person's own to sign again or to tell of.
    fn is_empty(&self) -> bool {
        matches!(self, Self::Sign { changes, cannot } if changes.is_empty() && cannot.is_empty())
    }

    /// The core's answer, by the names the host's log, as this app reads it
    /// (`followed`), has for each person, as the prompt names them. A change
    /// that names nobody there is not shown, nor signed; an admission to a
    /// role the prompt has no words for can't be signed.
    fn of(again: &Again, followed: &MembershipLog) -> Self {
        let own = |change: &Change| OwnChange::of(change, followed);
        match again {
            Again::Sign { changes, cannot } => {
                let (signable, unknown): (Vec<_>, Vec<_>) = changes
                    .iter()
                    .filter_map(own)
                    .partition(|change| change.role.as_ref().is_none_or(|role| restorable(role)));
                Self::Sign {
                    changes: signable,
                    cannot: unknown
                        .into_iter()
                        .map(|change| (change, CannotWhy::UnknownRole))
                        .chain(
                            cannot.iter().filter_map(|(change, why)| {
                                Some((own(change)?, CannotWhy::of(why)))
                            }),
                        )
                        .collect(),
                }
            }
            Again::NotAnOwner { back } => Self::NotAnOwner {
                back: back.as_ref().map(|back| match back {
                    WayBack::SignedBy(member) => Back::SignedBy(Named::of(member)),
                    WayBack::NewInvite => Back::NewInvite,
                }),
            },
            Again::Unread => Self::Unread,
        }
    }
}

impl OwnChange {
    fn of(change: &Change, followed: &MembershipLog) -> Option<Self> {
        match change {
            Change::Removal { departed, .. } => Some(Self {
                kind: OwnKind::Removal,
                person: Named::of(&followed.person(&departed.principal)?.member),
                role: None,
            }),
            Change::Member { member, .. } => Some(Self {
                kind: OwnKind::Admission,
                person: Named::of(member),
                role: Some(member.role.clone()),
            }),
            Change::Leave { .. } | Change::Unknown => None,
        }
    }
}

impl CannotWhy {
    fn of(cannot: &Cannot) -> Self {
        match cannot {
            Cannot::SeenGone => Self::SeenGone,
            Cannot::Taken => Self::Taken,
            Cannot::UsedThere => Self::UsedThere,
            Cannot::HandleTaken => Self::HandleTaken,
            Cannot::OwnerUnbound => Self::OwnerUnbound,
            Cannot::NoAuthority(_) => Self::NotAllowed,
        }
    }
}

/// One change the host lost.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LostRow {
    pub kind: LostKind,
    pub person: Named,
    /// Who made it. Nobody for a leave: its person made it.
    pub by: Option<Named>,
    /// What the app's person may do about it with the ordinary actions.
    pub action: LostAction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LostKind {
    Removal,
    Admission,
    Leave,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LostAction {
    Remove,
    Invite,
    None,
}

/// Someone, as a log names them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Named {
    pub principal: PrincipalId,
    pub handle: String,
    pub name: String,
}

impl Named {
    fn of(member: &Member) -> Self {
        Self {
            principal: member.principal.clone(),
            handle: member.handle.as_str().to_owned(),
            name: member.display_name.clone(),
        }
    }
}

/// One entry to give the host.
#[derive(Clone, Debug)]
pub(super) enum Give {
    /// The next of the log it lost, with the certificate of whom it let in.
    Extend(LogEntry, Option<DeviceCertificate>),
    /// One of this app's own that the host has another history in place of,
    /// to keep beside its log (rule 5).
    KeepBeside(LogEntry),
}

impl Give {
    pub(super) fn entry(&self) -> &LogEntry {
        match self {
            Self::Extend(entry, _) | Self::KeepBeside(entry) => entry,
        }
    }
}

/// What one decision gives the host, still to go, in order.
#[derive(Clone, Debug)]
pub(super) struct Sending {
    /// The decision they come from: a later one stops them.
    pub(super) decision: u64,
    pub(super) entries: VecDeque<Give>,
    /// Not before then: apps that decided at once begin apart.
    pub(super) not_before: Instant,
    /// What this decision gave already: each entry goes once until the
    /// decision is made anew, whatever a host answers and keeps.
    pub(super) given: HashSet<EntryHash>,
}

/// How often one process gives a host the same entry, whatever the decision.
/// A host that went back again before a reading saw what it was given gets it
/// again; one that answers `done` and keeps nothing, or that makes the app
/// decide anew at every reading, gets it no more often than this, and the
/// sending ends (K2's review of #1773, the lead's recheck 2).
pub(super) const GIVE_TIMES: u32 = 3;

impl Sending {
    /// A decision's first sending.
    pub(super) fn new(decision: u64, entries: VecDeque<Give>, not_before: Instant) -> Self {
        Self {
            decision,
            entries,
            not_before,
            given: HashSet::new(),
        }
    }

    /// What it gave goes again, short of `GIVE_TIMES`.
    pub(super) fn give_again(&mut self) {
        self.given.clear();
    }

    /// What it still has to give: not what it gave, nor what this process
    /// gave `GIVE_TIMES` already, by this decision or any before (`gives`).
    pub(super) fn to_give<'a>(
        &'a self,
        organization: &'a OrgId,
        gives: &'a HashMap<EntryHash, u32>,
    ) -> impl Iterator<Item = &'a Give> + 'a {
        self.entries.iter().filter(move |give| {
            give.entry().hash(organization).is_some_and(|hash| {
                !self.given.contains(&hash)
                    && gives.get(&hash).is_none_or(|times| *times < GIVE_TIMES)
            })
        })
    }
}

/// What a reading decided about a host that went back.
pub(super) enum Decided {
    /// Nothing went back.
    Nothing,
    /// The log this app kept does not reach the newest entry it followed.
    CannotTell,
    /// The host's log is this app's, shorter: these go back, in order.
    Send(Vec<Give>),
    /// The host took another history: the app follows it, keeps its own
    /// entries beside it, gives the host those it does not keep yet, and tells
    /// what was lost.
    Parted {
        restored: Restored,
        /// The app's own history from where the host's parted from it: kept
        /// beside the log the app follows from now on, and what the host
        /// does not keep beside its log yet goes to it.
        set_aside: Vec<LogEntry>,
    },
    /// One of the logs does not hold: a reading says so as ever.
    Broken,
}

/// What the app compares: its own log as it kept it, and the host's.
pub(super) struct Compared<'a> {
    pub(super) organization: &'a OrgId,
    pub(super) root_key: &'a PublicKey,
    pub(super) keys: &'a OrganizationKeys,
    pub(super) me: &'a PersonRef,
    pub(super) seen: &'a Seen,
    /// The newest entry the record followed.
    pub(super) followed_to: LogHead,
    pub(super) own: &'a KeptLog,
    pub(super) theirs: &'a [LogEntry],
    pub(super) beside: &'a [LogEntry],
}

impl Compared<'_> {
    /// Decides, by the core's rules, what the host's log is to the one this
    /// app kept.
    pub(super) fn decide(&self) -> Decided {
        if !reaches(self.organization, &self.own.entries, self.followed_to) {
            return Decided::CannotTell;
        }
        let devices = Devices::of(self.organization, self.keys, &self.own.devices);
        let may_attest = |member: &Member| devices.attests(member);
        let reader = Reader {
            organization: self.organization,
            root_key: self.root_key,
            keys: self.keys,
            me: self.me,
            seen: self.seen,
            may_attest: &may_attest,
        };
        let logs = Logs {
            ours: &self.own.entries,
            theirs: self.theirs,
            beside: self.beside,
        };
        match reader.compare(logs) {
            WentBack::No => Decided::Nothing,
            WentBack::Shorter(entries) => Decided::Send(
                entries
                    .into_iter()
                    .map(|entry| {
                        let device = devices.of_entry(&entry).cloned();
                        Give::Extend(entry, device)
                    })
                    .collect(),
            ),
            WentBack::Parted(parted) => Decided::Parted {
                restored: Restored {
                    lost: parted.lost.iter().map(row).collect(),
                    own: Some(OwnAgain::of(&parted.again, &parted.followed))
                        .filter(|own| !own.is_empty()),
                    no_owner_left: !parted.owners_left,
                    ..Restored::default()
                },
                set_aside: parted
                    .set_aside
                    .iter()
                    .map(|aside| aside.entry.clone())
                    .collect(),
            },
            WentBack::DoesNotHold(_) | WentBack::OwnLogStops(_) => Decided::Broken,
        }
    }
}

/// The certificates of the devices this app kept, each only for the person
/// whose key signed it.
pub(super) struct Devices<'a> {
    organization: &'a OrgId,
    keys: &'a OrganizationKeys,
    by_principal: HashMap<&'a PrincipalId, Vec<&'a DeviceCertificate>>,
}

impl<'a> Devices<'a> {
    pub(super) fn of(
        organization: &'a OrgId,
        keys: &'a OrganizationKeys,
        devices: &'a [DeviceCertificate],
    ) -> Self {
        let mut by_principal: HashMap<_, Vec<_>> = HashMap::new();
        for device in devices {
            by_principal
                .entry(&device.statement.principal)
                .or_default()
                .push(device);
        }
        Self {
            organization,
            keys,
            by_principal,
        }
    }

    /// The certificate of a device of whom `member` is, if this app kept one.
    pub(super) fn of_member(&self, member: &Member) -> Option<&'a DeviceCertificate> {
        let person = (member.principal.clone(), member.person_key);
        self.by_principal
            .get(&member.principal)?
            .iter()
            .rev()
            .copied()
            .find(|device| certifies(self.organization, self.keys, &person, device))
    }

    /// The certificate that goes with `entry`: of whom it let in, the newest
    /// this app kept of theirs.
    fn of_entry(&self, entry: &LogEntry) -> Option<&'a DeviceCertificate> {
        let (principal, person_key) = let_in(entry)?;
        let person = (principal, person_key);
        self.by_principal
            .get(&person.0)?
            .iter()
            .rev()
            .copied()
            .find(|device| certifies(self.organization, self.keys, &person, device))
    }

    /// Whether `member` has a device that may attest with presence: one in
    /// a keystore bound to the system (4.7 rule 2). No certificate, no.
    pub(super) fn attests(&self, member: &Member) -> bool {
        self.of_member(member).is_some_and(|device| {
            device.statement.keystore_class.as_str() == KeystoreClass::OS_BOUND
        })
    }
}

/// Whether `entries`, from the first, hold `head` as the entry at its number.
fn reaches(organization: &OrgId, entries: &[LogEntry], head: LogHead) -> bool {
    if head == LogHead::START {
        return true;
    }
    usize::try_from(head.seq)
        .ok()
        .and_then(|seq| entries.get(seq.checked_sub(1)?))
        .and_then(|entry| entry.hash(organization))
        .is_some_and(|hash| hash == head.hash)
}

fn row(lost: &Lost) -> LostRow {
    match lost {
        Lost::Removal {
            by,
            person,
            removable,
        } => LostRow {
            kind: LostKind::Removal,
            person: Named::of(person),
            by: Some(Named::of(by)),
            action: match removable {
                true => LostAction::Remove,
                false => LostAction::None,
            },
        },
        Lost::Admission { by, person, anew } => LostRow {
            kind: LostKind::Admission,
            person: Named::of(person),
            by: Some(Named::of(by)),
            action: match anew {
                true => LostAction::Invite,
                false => LostAction::None,
            },
        },
        Lost::Leave { person } => LostRow {
            kind: LostKind::Leave,
            person: Named::of(person),
            by: None,
            action: LostAction::None,
        },
    }
}

/// When this device begins sending what a host that went back to `head`
/// lost, after a decision: spread over [`START_SPREAD`] by the device's own
/// key, so that apps that decide in the same second begin apart.
pub(super) fn start_delay(device_key: &PublicKey, organization: &OrgId, head: LogHead) -> Duration {
    let mut hash = Sha256::new();
    hash.update(b"dure-team-send-back");
    hash.update(serde_json::to_vec(device_key).unwrap_or_default());
    hash.update(organization.as_str().as_bytes());
    hash.update(serde_json::to_vec(&head).unwrap_or_default());
    let digest = hash.finalize();
    let mut first = [0_u8; 8];
    first.copy_from_slice(&digest[..8]);
    let spread = START_SPREAD.as_millis().max(1) as u64;
    Duration::from_millis(u64::from_be_bytes(first) % spread)
}

/// What one turn of sending did.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SendBack {
    /// Nothing to send.
    Done,
    /// Not yet: this long still.
    Wait(Duration),
    /// This many went; a reading comes next.
    Sent(usize),
    /// Another app gives the host the same entries, or the host has
    /// another history now: a reading decides anew.
    Stopped,
}

impl DeviceClient {
    /// The number of the decision that gives the host something now, or 0.
    pub fn giving(&self, kept: &Kept) -> u64 {
        self.followed(kept)
            .map_or(0, |followed| lock(&followed).giving())
    }

    /// Whether the newest decision about a host that went back still has
    /// entries to give it.
    pub fn gives_back(&self, kept: &Kept) -> bool {
        let organization = &kept.joined().organization;
        self.followed(kept).is_ok_and(|followed| {
            let followed = lock(&followed);
            followed.sending().is_some_and(|sending| {
                sending
                    .to_give(organization, followed.gives())
                    .next()
                    .is_some()
            })
        })
    }

    /// What the person is told about a host that went back, as the newest
    /// reading decided.
    pub fn restored(&self, kept: &Kept) -> Result<Option<Restored>, Failed> {
        let followed = self.followed(kept)?;
        let restored = lock(&followed).restored().cloned();
        Ok(restored)
    }

    /// Gives the host back, in order, entries it lost that the last reading
    /// decided to send, at most [`MAX_SEND`] of them, never before the
    /// decision's time. Each entry goes only after the host shows it has the
    /// one before as its newest: one it has already, or another entry there,
    /// stops the turn. A later decision stops it too. The log's lock is held
    /// only to look and to take an entry off, never while the host is asked.
    pub fn send_back(&self, kept: &Kept, now: Instant) -> Result<SendBack, Failed> {
        let followed = self.followed(kept)?;
        let organization = &kept.joined().organization;
        let (decision, batch) = {
            let mut followed = lock(&followed);
            let Some(sending) = followed.sending() else {
                return Ok(SendBack::Done);
            };
            let (decision, not_before) = (sending.decision, sending.not_before);
            let batch: Vec<_> = sending
                .to_give(organization, followed.gives())
                .take(MAX_SEND)
                .cloned()
                .collect();
            if batch.is_empty() {
                followed.nothing_left();
                return Ok(SendBack::Done);
            }
            if now < not_before {
                return Ok(SendBack::Wait(not_before - now));
            }
            (decision, batch)
        };
        let mut sent = 0;
        for give in batch {
            let hash = give.entry().hash(organization);
            let (command, id, seq) = match give {
                Give::Extend(entry, device) => {
                    let seq = entry.statement.seq;
                    // The host's entry at this number, if it has one: one it
                    // has already, as another app gave it, or another one
                    // there, stops this turn.
                    if let Some(there) = self.entry_at(kept, seq)? {
                        let same = there.hash(organization) == entry.hash(organization);
                        let mut followed = lock(&followed);
                        match same {
                            true => followed.held_through(decision, seq),
                            false => followed.stop(decision),
                        }
                        return Ok(SendBack::Stopped);
                    }
                    let id = give_id("extend", &entry);
                    let command = Command::ExtendLog {
                        entry: Box::new(entry),
                        device_certificate: device.map(Box::new),
                    };
                    (command, id, Some(seq))
                }
                Give::KeepBeside(entry) => {
                    let id = give_id("beside", &entry);
                    let command = Command::KeepSuperseded {
                        entry: Box::new(entry),
                    };
                    (command, id, None)
                }
            };
            // Asked again: a reading may have decided anew while the host was.
            if lock(&followed).decision() != decision {
                return Ok(SendBack::Stopped);
            }
            match self.command(kept, &["members.v1"], &command, &id) {
                Ok(_) => {
                    lock(&followed).gave(decision, hash);
                    sent += 1;
                }
                Err(failed) => match refusal(&failed) {
                    // For now only, or not answered: the next turn tries it.
                    Some(Refusal::Busy { .. } | Refusal::DiskLow) | None => return Err(failed),
                    // Each member gives a host only so many to keep beside: none
                    // of this history goes any more.
                    Some(Refusal::Limited { .. }) if seq.is_none() => {
                        lock(&followed).refused_aside(decision, hash, true);
                        return Ok(SendBack::Stopped);
                    }
                    // An entry it will not keep beside its log does not go
                    // again for this history.
                    Some(_) if seq.is_none() => {
                        lock(&followed).refused_aside(decision, hash, false);
                        return Ok(SendBack::Stopped);
                    }
                    // Anything else the host answers this entry the same
                    // again: the attempt ends, and a reading decides anew.
                    Some(_) => {
                        lock(&followed).stop(decision);
                        return Ok(SendBack::Stopped);
                    }
                },
            }
        }
        Ok(SendBack::Sent(sent))
    }
}

impl DeviceClient {
    /// The host's entry at number `seq`, if it has one.
    fn entry_at(&self, kept: &Kept, seq: u64) -> Result<Option<LogEntry>, Failed> {
        let asked = Query::Members {
            after: seq - 1,
            superseded_after: u64::MAX,
            limit: 1,
        };
        let answer = self.query::<Answer>(kept, &["members.v1"], &asked)?;
        match answer.document {
            Answer::Members(page) => Ok(page
                .entries
                .into_iter()
                .map(|logged| logged.entry)
                .find(|entry| entry.statement.seq == seq)),
            _ => Err(Failed {
                error: ClientError::Frame,
                key_use: Some(answer.key_use),
            }),
        }
    }
}

/// The client id of the command that gives `entry`, as `kind`: the same for
/// every try, so a lost reply sends the same change again.
fn give_id(kind: &str, entry: &LogEntry) -> ClientId {
    let hash = serde_json::to_vec(&entry.statement)
        .map(Sha256::digest)
        .map(|digest| {
            digest[..8]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        })
        .unwrap_or_default();
    ClientId::new(format!("{kind}-{}-{hash}", entry.statement.seq)).expect("a client id")
}

/// The host's refusal in `failed`, read as one.
pub(super) fn refusal(failed: &Failed) -> Option<Refusal> {
    match &failed.error {
        ClientError::Refused(document) => serde_json::from_value(document.clone()).ok(),
        _ => None,
    }
}

#[cfg(test)]
#[path = "went_back_tests.rs"]
mod tests;
