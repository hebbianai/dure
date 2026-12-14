//! The membership log this device follows for each organization it belongs
//! to (contract D0 4.1), and what that log says about its own person (11).
//!
//! The app reads the log from its first entry, with what it has seen in
//! every log before, which its sealed record keeps. Every entry is checked
//! by the identity module, and who is in comes from that log and from nothing
//! a host lists. The certificates of members' devices come with it, for the
//! messages they sign.
//!
//! A host's word that this device's person is gone is taken only when the
//! log says so (11): a removal of its own person and key in the log it
//! follows, or a removal that comes as the proof of a `revoked` and holds by
//! that log. Then the app drops the organization's keys and record, before
//! it saves what that reading has seen. Nothing else drops them: not a
//! refusal without proof, not `frozen`, not silence.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use dure_team::host::{Answer, Hello, Query, Refusal};
use dure_team::id::{OrgId, PrincipalId};
use dure_team::identity::{
    Broken, Change, DeviceCertificate, EntryHash, Gone, LogEntry, LogHead, Membership,
    MembershipLog, PersonRef, PublicKey, Seen, Trust, Use, MAX_BESIDE,
};
use serde_json::Value;

use super::chained::Chained;
use super::client::{Answered, ClientError, DeviceClient, Failed};
use super::kept_log::{device_of, DeviceKey, KeptLog};
use super::keys::OrganizationKeys;
use super::lock;
use super::management::SealedState;
use super::reading::heard;
use super::record::{Chain, Joined, Kept, Note, Progress};
use super::went_back::{start_delay, Compared, Decided, Give, Restored, Sending};

/// The most entries asked for at a time (D0 9.5 bounds the page).
const PAGE: usize = 50;

/// The most pages one reading asks for. A reading that stops there goes on
/// from where it stopped the next time. The tests reach a small one.
const MAX_PAGES: usize = if cfg!(test) { 8 } else { 400 };

/// The log the app follows for one organization, as far as it was read.
pub(super) struct Followed {
    pub(super) log: MembershipLog,
    /// The log's entries, from its first, and the certificates of members'
    /// devices that came with them, as kept beside the record
    /// (`kept_log.rs`): where a reading starts, also in another process, and
    /// what it reads again with what another program saw.
    kept: Chained<KeptLog>,
    /// The kept log came to the bound of what it may hold: this process
    /// reads on in memory, and keeps nothing more.
    full: bool,
    /// What the record had seen when this log last read or saved it.
    began_with: Seen,
    /// Whether a reading in this process reached the host's end: until one
    /// did, what this log holds may stop at a page that failed.
    read_through: bool,
    /// The certificates of devices that a page lacked were asked for again
    /// in this process.
    asked_devices: bool,
    /// The log this app kept, as it was before a host that went back was
    /// followed in memory: what that host's log is compared with.
    own: Option<KeptLog>,
    /// What the newest decision about a host that went back gives it back.
    sending: Option<Sending>,
    /// What the person is told about it.
    restored: Option<Restored>,
    /// How many decisions were made in this process: one sending stops when
    /// a later decision replaced its own.
    decisions: u64,
    /// The log this app kept did not reach the newest entry the record
    /// followed when it was read at a start: what a host lost can't be told.
    kept_short: bool,
    /// `own` is the app's history as kept beside the log it follows, whole
    /// as it was saved with the cut that left it.
    own_beside: bool,
    /// How many of the entries the host keeps beside its log `log` read
    /// (D0 4.1 rule 5): a reading asks only for those after them.
    beside_read: u64,
    /// The hashes of those entries: what of its own the app need not give
    /// the host to keep beside its log.
    host_beside: HashSet<EntryHash>,
    /// What the last decision about a host that went back was made on: the
    /// host's newest entry, how many entries it keeps beside its log, and
    /// the newest of `own`. While they stay the same, so does the decision.
    decided_on: Option<(LogHead, usize, LogHead)>,
    /// Entries of the history beside the log that the host refused to keep:
    /// they do not go again for that history.
    refused_beside: HashSet<EntryHash>,
    /// The host keeps no more of that history from this member: nothing
    /// more of it goes.
    aside_refused: bool,
    /// How many entries the host kept beside its log at the last reading
    /// that read them all: one that keeps fewer now lost some, and what it
    /// was given or refused goes again.
    host_kept: usize,
    /// How often this process gave the host each entry, by hash.
    gives: HashMap<EntryHash, u32>,
    /// Another program's reading took the place of this one's: what the
    /// host keeps beside its log is read anew at the next reading, and what
    /// is pending waits for it.
    beside_partial: bool,
}

impl Followed {
    /// What the newest decision still gives the host back.
    /// How often this process gave the host each entry, by hash.
    pub(super) fn gives(&self) -> &HashMap<EntryHash, u32> {
        &self.gives
    }

    pub(super) fn sending(&self) -> Option<&Sending> {
        self.sending.as_ref()
    }

    /// The app's own history kept beside the log.
    #[cfg(test)]
    pub(super) fn kept_beside(&self) -> &[LogEntry] {
        &self.kept.body.beside
    }

    /// What the person is told about a host that went back.
    pub(super) fn restored(&self) -> Option<&Restored> {
        self.restored.as_ref()
    }

    /// The decision that sends now, or none.
    pub(super) fn decision(&self) -> u64 {
        self.sending.as_ref().map_or(0, |sending| sending.decision)
    }

    fn sending_of(&mut self, decision: u64) -> Option<&mut Sending> {
        self.sending.as_mut().filter(|s| s.decision == decision)
    }

    /// The host's log has the entries of `decision` through `seq` now.
    pub(super) fn held_through(&mut self, decision: u64, seq: u64) {
        let Some(sending) = self.sending_of(decision) else {
            return;
        };
        while let Some(Give::Extend(entry, _)) = sending.entries.front() {
            if entry.statement.seq > seq {
                break;
            }
            sending.entries.pop_front();
        }
    }

    /// The host took `entry` of `decision`, or said it did: it goes no
    /// more until the decision is made anew, which the next reading does: a
    /// host that took it has another newest entry then, and one that went
    /// back again meanwhile gets it again.
    pub(super) fn gave(&mut self, decision: u64, entry: Option<EntryHash>) {
        let (Some(sending), Some(entry)) = (self.sending_of(decision), entry) else {
            return;
        };
        sending.given.insert(entry);
        *self.gives.entry(entry).or_default() += 1;
        self.decided_on = None;
    }

    /// Nothing of the log goes back any more; entries set aside still do.
    fn stop_extending(&mut self) {
        if let Some(sending) = self.sending.as_mut() {
            sending
                .entries
                .retain(|give| matches!(give, Give::KeepBeside(_)));
        }
        if self.sending.as_ref().is_some_and(|s| s.entries.is_empty()) {
            self.sending = None;
        }
    }

    /// The app's own entries kept beside the log that the host does not keep
    /// yet go to it to keep beside its own (D0 4.1 rule 5). A decision goes
    /// on while what is pending is among what it gives.
    fn pend_beside(&mut self, pending: Vec<LogEntry>, start: impl FnOnce() -> Instant) {
        let current = self.sending.as_ref().filter(|s| {
            s.entries
                .iter()
                .all(|give| matches!(give, Give::KeepBeside(_)))
        });
        let Some(current) = current else {
            // Giving the log back comes first.
            if self.sending.is_none() && !pending.is_empty() {
                self.decisions += 1;
                let gives = pending.into_iter().map(Give::KeepBeside).collect();
                self.sending = Some(Sending::new(self.decisions, gives, start()));
            }
            return;
        };
        let among = pending
            .iter()
            .all(|entry| current.entries.iter().any(|give| give.entry() == entry));
        match (pending.is_empty(), among) {
            (true, _) => self.sending = None,
            (false, true) => {
                if let Some(sending) = self.sending.as_mut() {
                    sending.entries = pending.into_iter().map(Give::KeepBeside).collect();
                }
            }
            (false, false) => {
                self.decisions += 1;
                let gives = pending.into_iter().map(Give::KeepBeside).collect();
                self.sending = Some(Sending::new(self.decisions, gives, start()));
            }
        }
    }

    /// What signing again works from (PR 4 of #1402): this app's own
    /// history that the host took another in place of, the host's log as
    /// this app follows it, the certificates this app kept, what it has seen
    /// and the newest entry it follows. None where it set no history aside.
    pub(super) fn restore_inputs(&self) -> Option<RestoreInputs> {
        Some(RestoreInputs {
            own: self.kept.body.own_history()?,
            theirs: self.kept.body.entries.clone(),
            devices: self.kept.body.devices.clone(),
            seen: self.log.seen().clone(),
            head: self.log.head(),
        })
    }

    /// The host took another way: nothing more of `decision` goes.
    pub(super) fn stop(&mut self, decision: u64) {
        if self.sending_of(decision).is_some() {
            self.sending = None;
            self.nothing_left();
        }
    }

    /// Nothing is left to give: the person is told it is not given now.
    pub(super) fn nothing_left(&mut self) {
        if let Some(restored) = self.restored.as_mut() {
            restored.sending = false;
        }
        if self.restored.as_ref() == Some(&Restored::default()) {
            self.restored = None;
        }
    }

    /// The host refused to keep `entry` beside its log: it does not go again
    /// for this history. `limited`: it keeps no more of it from this member
    /// at all, and the person is told.
    pub(super) fn refused_aside(&mut self, decision: u64, entry: Option<EntryHash>, limited: bool) {
        if self.sending_of(decision).is_none() {
            return;
        }
        self.refused_beside.extend(entry);
        if limited {
            self.aside_refused = true;
            let restored = self.restored.get_or_insert_with(Restored::default);
            restored.set_aside_refused = true;
        }
        self.stop(decision);
    }

    /// The number of the decision that gives the host something now.
    pub(super) fn giving(&self) -> u64 {
        self.decision()
    }

    /// How many entries the host keeps beside its log this app holds.
    #[cfg(test)]
    pub(super) fn host_beside_len(&self) -> usize {
        self.host_beside.len()
    }

    /// Takes what a reading decided about a host that went back. What was
    /// told as lost stays told until a reading finds it is not; entries set
    /// aside go by what is pending, not by a decision.
    fn decided(&mut self, decided: Decided, start: impl FnOnce() -> Instant) {
        match decided {
            Decided::Broken => {}
            Decided::Nothing => {
                self.stop_extending();
                if let Some(restored) = self.restored.as_mut() {
                    restored.sending = false;
                    restored.cannot_tell = false;
                }
            }
            Decided::CannotTell => {
                self.stop_extending();
                let restored = self.restored.get_or_insert_with(Restored::default);
                restored.cannot_tell = true;
                restored.sending = false;
            }
            Decided::Parted { restored, .. } => {
                self.stop_extending();
                self.restored = Some(restored);
            }
            Decided::Send(entries) => {
                // The same ending as the decision that sends now: it goes on
                // as it was, from where it is, with what it gave.
                let last = |give: &Give| match give {
                    Give::Extend(entry, _) => Some(entry.clone()),
                    Give::KeepBeside(_) => None,
                };
                let same = self.sending.as_ref().is_some_and(|sending| {
                    sending.entries.back().and_then(last) == entries.last().and_then(last)
                });
                match same {
                    // Decided anew only when the host's newest entry, what it
                    // keeps beside its log, or the app's own log changed: what
                    // was given before goes again (K2's review).
                    true => {
                        if let Some(sending) = self.sending.as_mut() {
                            sending.entries = entries.into();
                            sending.give_again();
                        }
                    }
                    false => {
                        self.decisions += 1;
                        self.sending = Some(Sending::new(self.decisions, entries.into(), start()));
                    }
                }
                let restored = self.restored.get_or_insert_with(Restored::default);
                restored.sending = true;
                restored.cannot_tell = false;
            }
        }
        if self.restored.as_ref() == Some(&Restored::default()) {
            self.restored = None;
        }
    }

    /// The host is not behind: nothing went back, or all of it is back.
    /// What another history it took lost is still told, and the app's own
    /// entries set aside still go to it to keep beside its log.
    fn caught_up(&mut self) {
        self.kept_short = false;
        self.own = None;
        self.own_beside = false;
        self.decided_on = None;
        self.stop_extending();
        if let Some(restored) = self.restored.as_mut() {
            restored.sending = false;
            restored.cannot_tell = false;
        }
        if self.restored.as_ref() == Some(&Restored::default()) {
            self.restored = None;
        }
    }
}

/// What signing again works from ([`Followed::restore_inputs`]).
pub(super) struct RestoreInputs {
    pub own: KeptLog,
    pub theirs: Vec<LogEntry>,
    pub devices: Vec<DeviceCertificate>,
    pub seen: Seen,
    pub head: LogHead,
}

/// Someone the followed log let in, as the app shows them.
#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub member: dure_team::identity::Member,
    /// Gone by the log, or because this app saw them go.
    pub gone: bool,
}

/// Why a reading stopped before the host's newest entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Why {
    /// An entry that does not hold.
    Entry(Broken),
    /// What the app has seen would pass what its record can keep: a host
    /// that grows it with entries that change nothing.
    TooMuchSeen,
    /// The host's log does not reach the newest entry this app followed, or
    /// has another entry there: it went back, or shows another history. What
    /// it served is incomplete, not the log's end.
    Behind,
}

/// The most of `Seen` a reading lets grow, written: well under what a
/// record may hold, so that a drop can always be sealed beside it. The
/// tests reach a small one.
const SEEN_BUDGET: usize = if cfg!(test) {
    8 * 1024
} else {
    2 * 1024 * 1024
};

/// The most one entry adds to `Seen`, written: its hash (67 bytes), a key
/// (under 70) and whom it names (an id of at most 128 bytes and a key, under
/// 240).
const MOST_SEEN_PER_ENTRY: usize = 512;

/// How much of `Seen` there is, written.
fn seen_size(log: &MembershipLog) -> usize {
    serde_json::to_vec(log.seen()).map_or(usize::MAX, |written| written.len())
}

/// What one reading lets a log's `Seen` grow to. It writes `Seen` out only
/// when the entries taken since could have passed the budget.
struct SeenBudget {
    written: usize,
    since: usize,
}

impl SeenBudget {
    fn of(log: &MembershipLog) -> Self {
        Self {
            written: seen_size(log),
            since: 0,
        }
    }

    /// Takes `entries` into `log` in order, and stops at the first that does
    /// not hold or that takes `Seen` past the budget.
    fn extend<'e>(
        &mut self,
        log: &mut MembershipLog,
        joined: &Joined,
        keys: &OrganizationKeys,
        entries: impl IntoIterator<Item = &'e LogEntry>,
    ) -> Result<(), Why> {
        for entry in entries {
            let before = log.head().seq;
            log.extend(
                &joined.organization,
                &joined.root_key,
                keys,
                std::iter::once(entry),
            )
            .map_err(Why::Entry)?;
            // One the log held already adds nothing.
            if log.head().seq == before {
                continue;
            }
            self.since += 1;
            if self.written + self.since * MOST_SEEN_PER_ENTRY > SEEN_BUDGET {
                self.written = seen_size(log);
                self.since = 0;
                if self.written > SEEN_BUDGET {
                    return Err(Why::TooMuchSeen);
                }
            }
        }
        Ok(())
    }
}

impl Followed {
    /// The number of the newest entry of the log.
    pub(super) fn log_head(&self) -> u64 {
        self.newest().seq
    }

    fn newest(&self) -> LogHead {
        self.log.head()
    }

    /// Whether a reading in this process reached the host's end: until one
    /// did, the log may be the kept one, or stop at a page that failed.
    pub(super) fn read_through(&self) -> bool {
        self.read_through
    }

    /// The certificates of members' devices that came with the log.
    pub(super) fn devices(&self) -> &[DeviceCertificate] {
        &self.kept.body.devices
    }
}

/// What one reading of pages found besides the log.
#[derive(Default)]
struct Pages {
    /// The proof of a `revoked` that answered it.
    proof: Option<LogEntry>,
    broken: Option<Why>,
    /// Entries of a `revoked` did not continue the log.
    revoked_broke: bool,
    /// The host's log lacks the newest entry this one held: it is shorter.
    short: bool,
    /// The page that showed it, when it was asked from the first entry: the
    /// host's log read from there begins with it.
    served: Option<Served>,
    /// What the host keeps beside its log, in the order it got them, from
    /// the number asked for on (D0 4.1 rule 5).
    beside: Vec<LogEntry>,
    /// Their hashes: one served again is not taken twice.
    beside_hashes: HashSet<EntryHash>,
    /// The most telling of what the host's counts said on the way.
    key_use: Option<Use>,
}

/// Whether `entry` gives a name longer than the core takes in a log or
/// beside it (`Change::is_too_long` in the core).
fn too_long(entry: &LogEntry) -> bool {
    match &entry.statement.change {
        Change::Member { member, .. } => {
            member.display_name.len() > dure_team::conversation::MAX_NAME_BYTES
        }
        _ => false,
    }
}

/// What the history the app left last, kept beside `body`'s log, lost on
/// that log: told again after a start, and after a reading took entries
/// while it is told.
fn lost_again(
    joined: &Joined,
    keys: &OrganizationKeys,
    seen: &Seen,
    body: &KeptLog,
) -> Option<Restored> {
    let own = body.own_history()?;
    let me = PersonRef {
        principal: joined.principal.clone(),
        person_key: joined.person_key,
    };
    let compared = Compared {
        organization: &joined.organization,
        root_key: &joined.root_key,
        keys,
        me: &me,
        seen,
        followed_to: LogHead::START,
        own: &own,
        theirs: &body.entries,
        beside: &[],
    };
    match compared.decide() {
        Decided::Parted { restored, .. } => Some(restored),
        _ => None,
    }
}

/// Everyone `log` let in, with their names and roles as it has them, and
/// whether they are gone: by the log, or because this app saw them go.
fn people_of(log: &MembershipLog) -> Vec<Person> {
    log.people()
        .filter(|person| person.came.is_some())
        .map(|person| Person {
            gone: !person.is_in() || log.saw_go(&person.member.person_key),
            member: person.member.clone(),
        })
        .collect()
}

/// Someone the log let in, by their id and key.
pub(super) type LetIn = (PrincipalId, PublicKey);

/// Where a reading keeps the entries it took, and whose devices'
/// certificates it takes when they come again with entries the log holds.
struct Keeping<'k> {
    log: &'k mut KeptLog,
    lacking: HashSet<LetIn>,
}

/// A page of the log as the host served it: its entries, each with the
/// certificate of a device of whom it let in; what it keeps beside the log;
/// and whether more follow.
struct Served {
    entries: Vec<(LogEntry, Option<DeviceCertificate>)>,
    beside: Vec<LogEntry>,
    more: bool,
}

/// How a reading asks: with `check`, the host serves again the entries the
/// log holds from that one on; `first`, a page it has from the host already;
/// `beside_after`, how many of the entries kept beside the log it read
/// before.
#[derive(Default)]
struct Asking {
    check: Option<u64>,
    first: Option<Served>,
    beside_after: u64,
}

/// What a reading of the log found.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reading {
    /// The log as far as the host gave it, which held. `head` is its newest
    /// entry's number.
    Read { head: u64 },
    /// The reading stopped before the host's newest entry, and the app keeps
    /// what came before (4.1): the host shows something this app does not
    /// take.
    Broken { head: u64, why: Why },
    /// The log shows this device's person removed, by an owner it has not
    /// seen go. The organization's keys and record are gone.
    Removed,
    /// The host sent a removal that does not follow this log, and its own
    /// log, read from its first entry, does not remove this device: it does
    /// not hold, or it is another one. The keys stay; the person is told
    /// that the host shows another membership.
    Conflict { head: u64 },
}

impl Reading {
    /// Whether the host's log is another one than this app followed: it went
    /// back, or shows another history. Nothing where the reading stopped for
    /// another reason, or before its first entry held: that shows neither.
    pub(super) fn shows_another(self) -> Option<bool> {
        match self {
            Self::Read { .. } => Some(false),
            Self::Conflict { .. }
            | Self::Broken {
                why: Why::Behind, ..
            }
            | Self::Broken {
                head: 1..,
                why: Why::Entry(Broken::OutOfOrder { .. } | Broken::OtherHistory { .. }),
            } => Some(true),
            Self::Broken { .. } | Self::Removed => None,
        }
    }
}

impl DeviceClient {
    /// Reads the organization's membership log on from where the app's log
    /// ends, until the host has no more or ends it with a `revoked`, and
    /// keeps what this reading has seen.
    pub fn follow(&self, kept: &Kept) -> Result<Reading, Failed> {
        self.follow_after(kept, None)
    }

    /// As [`Self::follow`], after a call was refused as `revoked` with
    /// `proof`: the reading weighs it as if the host had sent it with the
    /// log, unless the host sends one with the log itself.
    pub fn follow_after(&self, kept: &Kept, proof: Option<LogEntry>) -> Result<Reading, Failed> {
        self.follow_heard(kept, proof).map(|(reading, _)| reading)
    }

    /// As [`Self::follow`], with the most telling of what the host's counts
    /// said, when the host was asked.
    pub fn follow_telling(&self, kept: &Kept) -> Result<(Reading, Option<Use>), Failed> {
        self.follow_heard(kept, None)
    }

    fn follow_heard(
        &self,
        kept: &Kept,
        proof: Option<LogEntry>,
    ) -> Result<(Reading, Option<Use>), Failed> {
        let followed = self.followed(kept)?;
        let mut followed = lock(&followed);
        let joined = kept.joined();
        let keys = self.organizations.keys(kept).map_err(ClientError::from)?;

        if !kept.is_joining() {
            self.start_from_kept(kept, &keys, &mut followed)?;
        }
        let began_head = followed.log.head();
        // Every reading begins with the newest entry the app holds, to see
        // whether the host still has it: it may have gone back meanwhile,
        // after a start or while the app is open (D0 4.1 rule 4).
        // The first check in this process begins at the first entry that let
        // in someone whose device's certificate the app lacks, to ask for it
        // again; any later one at the newest entry.
        let checking = !kept.is_joining();
        let (from, lacking) = match checking && !followed.asked_devices {
            true => lacking_people(
                &followed.kept.body,
                &followed.log,
                &joined.organization,
                &keys,
            ),
            false => (None, HashSet::new()),
        };
        let check = checking.then(|| from.unwrap_or(began_head.seq));
        let followed_own_beside = followed.own_beside;
        let followed_beside_read = followed.beside_read;
        let Followed {
            log,
            kept: chain,
            asked_devices,
            own,
            beside_read,
            host_beside,
            decided_on,
            refused_beside,
            aside_refused,
            beside_partial,
            ..
        } = &mut *followed;
        let keeping = Keeping {
            log: &mut chain.body,
            lacking,
        };
        let asking = Asking {
            check,
            beside_after: followed_beside_read,
            ..Asking::default()
        };
        let mut decided = None;
        let mut replaced_beside = false;
        let mut read = self.read_on(kept, &keys, log, Some(keeping), asking)?;
        // Asked for once a check came back, not by one that failed.
        *asked_devices |= checking;
        if read.short {
            // While the host is behind, messages are judged and signed on its
            // log, read from its first entry, as before the log was kept. The
            // kept files stay as they are: only a log that reaches the newest
            // entry the record followed is saved. Managing waits for one.
            // The log and its entries are swapped together, and only for a
            // reading that came back.
            let mut theirs = MembershipLog::read_by(joined.person_key, log.seen().clone());
            let mut their_entries = KeptLog::default();
            let keeping = Keeping {
                log: &mut their_entries,
                lacking: HashSet::new(),
            };
            let served = read.served.take();
            let asking = Asking {
                first: served,
                ..Asking::default()
            };
            let again = self.read_on(kept, &keys, &mut theirs, Some(keeping), asking)?;
            // The log this app kept, as it was before a host that went back
            // is followed in memory.
            own.get_or_insert_with(|| chain.body.clone());
            chain.body.replace_with(their_entries);
            *log = theirs;
            read.key_use = heard(read.key_use, again.key_use);
            read.broken = again.broken;
            read.beside = again.beside;
            // The host's log from its first entry: what it keeps beside it is
            // read whole again.
            replaced_beside = true;
            // The log from its first entry decides, and the proof that came
            // with it.
            read.proof = again.proof;
            read.revoked_broke = again.revoked_broke;
        }
        // While a host that went back is followed, every reading asks what its
        // log is now to the one this app kept (D0 4.1 rule 4): more of it back,
        // all of it, or another history taken meanwhile.
        let own_beside = followed_own_beside;
        // While nothing it was made on changed, the decision stands: the
        // logs are not compared again from their first entries.
        let on = own.as_ref().map(|own| {
            let newest = own.entries.last().map_or(LogHead::START, |entry| LogHead {
                seq: entry.statement.seq,
                hash: entry
                    .hash(&joined.organization)
                    .unwrap_or(LogHead::START.hash),
            });
            (
                log.head(),
                *beside_read as usize + read.beside.len(),
                newest,
            )
        });
        let unchanged_since = on.is_some() && on == *decided_on && !replaced_beside;
        if let Some(own) = own.as_ref().filter(|_| !unchanged_since) {
            let current = self.current_record(kept)?;
            let progress = &current.joined().progress;
            let me = PersonRef {
                principal: joined.principal.clone(),
                person_key: joined.person_key,
            };
            let compared = Compared {
                organization: &joined.organization,
                root_key: &joined.root_key,
                keys: &keys,
                me: &me,
                seen: &progress.seen,
                // The app's history kept beside the log is whole: nothing of
                // it is missing to tell.
                followed_to: match own_beside {
                    true => LogHead::START,
                    false => progress.head,
                },
                own,
                theirs: &chain.body.entries,
                beside: &read.beside,
            };
            let decision = compared.decide();
            if let Decided::Parted { set_aside, .. } = &decision {
                // Kept beside the log this app follows now, and saved with the
                // cut; the host gets those it does not keep yet. What it
                // refused of another history no longer counts.
                if chain.body.set_aside(set_aside.clone()) {
                    refused_beside.clear();
                    *aside_refused = false;
                }
            }
            // A move onto another history is decided again until it is saved.
            *decided_on = on.filter(|_| !matches!(decision, Decided::Parted { .. }));
            decided = Some(decision);
        }
        // What the host keeps beside its log, read with it (rule 5), before
        // what this reading saw is saved: a message signed on such a history
        // is judged on it, and what it shows is saved with the rest.
        if replaced_beside {
            *beside_read = 0;
            host_beside.clear();
        }
        // Read from where the last reading stopped, or from the first: all
        // the host keeps beside its log is known now.
        *beside_partial = false;
        if !read.beside.is_empty() {
            let _ = log.read_beside(&joined.organization, &joined.root_key, &keys, &read.beside);
            *beside_read += read.beside.len() as u64;
            host_beside.extend(
                read.beside
                    .iter()
                    .filter_map(|entry| entry.hash(&joined.organization)),
            );
        }
        if read.proof.is_none() && !read.revoked_broke {
            read.proof = proof;
        }
        let me = PersonRef {
            principal: joined.principal.clone(),
            person_key: joined.person_key,
        };
        let trust = Trust {
            organization: &joined.organization,
            root_key: &joined.root_key,
            log: &followed.log,
            keys: &keys,
        };
        let mut removed = trust.was_removed(&me) || self.left_in(kept, &followed.log, &me);
        let mut conflict = false;
        if let Some(proof) = read.proof.as_ref().filter(|_| !removed) {
            let in_log = proof
                .hash(&joined.organization)
                .is_some_and(|hash| followed.log.hash_at(proof.statement.seq) == Some(hash));
            if follows(&followed.log, proof) {
                removed = trust.proves_removal(&me, proof);
            } else if !in_log && !read.revoked_broke {
                // Any other proof is none (11 rule 3): the host's log is
                // another one, after it went back. Read that one from its
                // first entry, with what this app has seen, and ask there (4.1
                // rule 4). One that does not hold from the root key removes
                // nobody.
                let mut theirs =
                    MembershipLog::read_by(joined.person_key, followed.log.seen().clone());
                let again = self.read_on(kept, &keys, &mut theirs, None, Asking::default())?;
                read.key_use = heard(read.key_use, again.key_use);
                removed = Trust {
                    log: &theirs,
                    ..trust
                }
                .was_removed(&me)
                    || self.left_in(kept, &theirs, &me);
                conflict = !removed;
            }
        }
        if removed {
            let seen = followed.log.seen().clone();
            drop(followed);
            self.drop_organization(kept, seen)?;
            return Ok((Reading::Removed, read.key_use));
        }

        // What this reading saw is saved over what it began with, in one
        // write with the log it read. If another program saved something else
        // meanwhile, the log is read again with that, and what comes of it is
        // saved: never two of them joined, so that nothing one of them saw
        // makes what the other did not count.
        let began_with = followed.began_with.clone();
        let mut again = None;
        let mut behind = read.short;
        let joining = kept.is_joining();
        // Only a chain this app can write: one whose key is gone, or that
        // could not be cleared, writes nothing until it is read again.
        let usable = followed.kept.key.is_some() && !followed.kept.tampered;
        let current = self.current_record(kept)?;
        let progress = &current.joined().progress;
        // Only a log that reaches the newest entry the record followed is
        // kept: one that does not is a host behind, and never the app's own.
        let known = progress.head;
        let followed_to = known;
        let reaches =
            known == LogHead::START || followed.log.hash_at(known.seq) == Some(known.hash);
        // Or a host that took another history, which the app follows from now
        // on (D0 4.1 rule 4): its log in place of the app's, the app's own
        // entries beside it, and the newest entry the record follows, all in
        // the one write of the log's chain. Without that write nothing is cut,
        // and the next reading decides again.
        let following = matches!(decided, Some(Decided::Parted { .. }));
        // The chain holds the cut and what it left beside the log already,
        // as after a stop between its write and the record's: the record
        // alone moves.
        let cut_kept = following && usable && !followed.kept.body.has_changes();
        let saving = !joining
            && !followed.full
            && usable
            && (reaches || following)
            && followed.kept.body.has_changes();
        let unchanged = !saving
            && !cut_kept
            && followed.log.seen() == &began_with
            && followed.log.head() == began_head;
        let mut full = false;
        if unchanged && progress.seen == began_with {
            // Nothing new: nothing is written, and the newest entry the app
            // followed decides as ever.
            // A log that reaches the newest entry the record followed is not
            // behind, also after the host was; before there is one, a check
            // that found the host short says it is.
            let known = progress.head;
            behind = match known == LogHead::START {
                true => read.short,
                false => followed.log.hash_at(known.seq) != Some(known.hash),
            };
        } else {
            // Read again with what another program saved, if it saved
            // before this write: the closure finds out under the lock.
            let entries = followed.kept.body.entries.clone();
            let read_short = read.short;
            let Followed {
                log, kept: chain, ..
            } = &mut *followed;
            // Whether this write is the chain's, which alone moves the record
            // onto another history.
            let moving = std::cell::Cell::new(false);
            let mut write = |progress: &mut Progress| {
                if progress.seen != began_with {
                    let mut log = MembershipLog::read_by(joined.person_key, progress.seen.clone());
                    let _ = SeenBudget::of(&log).extend(&mut log, joined, &keys, &entries);
                    progress.seen = log.seen().clone();
                    again = Some(log);
                } else {
                    progress.seen = log.seen().clone();
                    again = None;
                }
                // The newest entry this app followed, in the same write: a log
                // that does not reach it, or has another entry there, shows
                // less than the app saw, and the newest stays as it was.
                let read = again.as_ref().unwrap_or(&*log);
                let known = progress.head;
                let reaches =
                    known == LogHead::START || read.hash_at(known.seq) == Some(known.hash);
                // Onto another history only from the newest entry this reading
                // began from: never over one another program saved meanwhile.
                let moves = moving.get() && known == followed_to;
                if reaches || moves {
                    progress.head = read.head();
                }
                behind = !moves && (!reaches || (read_short && known == LogHead::START));
            };
            moving.set(following);
            let saved = match saving {
                true => chain.save_with(&self.organizations, kept, &mut write),
                false => Ok(false),
            };
            moving.set(cut_kept);
            match saved {
                Ok(true) => {}
                // Past the bound: this process reads on in memory.
                Err(super::record::RecordError::Invalid("size")) => {
                    full = true;
                    self.organizations
                        .update_progress(kept, &mut write)
                        .map_err(ClientError::from)?;
                }
                // Not saved now: the record is still written, and the log is
                // read again next time.
                Ok(false) | Err(_) => {
                    self.organizations
                        .update_progress(kept, &mut write)
                        .map_err(ClientError::from)?;
                }
            }
        }
        if full {
            followed.full = true;
        }
        if let Some(log) = again {
            // What another program saw, read with this log, may show the
            // removal too: it is decided as for any reading.
            let removed = Trust {
                organization: &joined.organization,
                root_key: &joined.root_key,
                log: &log,
                keys: &keys,
            }
            .was_removed(&me)
                || self.left_in(kept, &log, &me);
            followed.log = log;
            followed.beside_read = 0;
            followed.host_beside.clear();
            followed.beside_partial = true;
            if removed {
                let seen = followed.log.seen().clone();
                drop(followed);
                self.drop_organization(kept, seen)?;
                return Ok((Reading::Removed, read.key_use));
            }
        }
        followed.began_with = followed.log.seen().clone();
        let head = followed.log.head().seq;
        let read_through = read.broken.is_none() && !behind && !conflict;
        // Taken back when a reading found the host short of the newest entry
        // this log holds: it went back meanwhile.
        followed.read_through = read_through || (followed.read_through && !read.short);
        // A host that went back: what this reading decided goes on to be
        // sent and told. Behind, with a kept log that does not reach what the
        // record followed, what the host lost can't be told, never that
        // nothing went back. One that is no longer behind needs nothing more,
        // though what another history lost is still told.
        let decided = match decided {
            None if behind && followed.kept_short => Some(Decided::CannotTell),
            decided => decided,
        };
        if let Some(decided) = decided {
            let host_head = followed.log.head();
            let delay = start_delay(&joined.device_key, &joined.organization, host_head);
            followed.decided(decided, || Instant::now() + delay);
        }
        if !behind {
            followed.caught_up();
            // What was told as lost is looked at again when entries came: a
            // change made again since is lost no more (K2's review).
            // So too the person's own, once signed again (PR 4).
            let told = followed.restored.as_ref().is_some_and(|restored| {
                !restored.lost.is_empty() || restored.own.is_some() || restored.no_owner_left
            });
            if told && followed.log.head() != began_head {
                let again = lost_again(joined, &keys, followed.log.seen(), &followed.kept.body)
                    .unwrap_or_default();
                if let Some(restored) = followed.restored.as_mut() {
                    restored.lost = again.lost;
                    restored.own = again.own;
                    restored.no_owner_left = again.no_owner_left;
                }
                if followed.restored.as_ref() == Some(&Restored::default()) {
                    followed.restored = None;
                }
            }
            // The app's own entries set aside that the host does not keep
            // yet go to it, whatever was decided, also after a start.
            // Not what it refused, nor anything once it keeps no more from
            // this member, until it keeps fewer than it did.
            if !followed.beside_partial {
                let kept_now = followed.host_beside.len();
                if kept_now < followed.host_kept {
                    followed.refused_beside.clear();
                    followed.aside_refused = false;
                    if let Some(sending) = followed.sending.as_mut() {
                        sending.give_again();
                    }
                }
                followed.host_kept = kept_now;
            }
            let organization = &joined.organization;
            let pending: Vec<LogEntry> = followed
                .kept
                .body
                .beside
                .iter()
                .filter(|_| !followed.aside_refused)
                .filter(|entry| {
                    entry.hash(organization).is_some_and(|hash| {
                        !followed.host_beside.contains(&hash)
                            && !followed.refused_beside.contains(&hash)
                            && followed.log.hash_at(entry.statement.seq) != Some(hash)
                    })
                })
                .cloned()
                .collect();
            let host_head = followed.log.head();
            let delay = start_delay(&joined.device_key, organization, host_head);
            if !followed.beside_partial {
                followed.pend_beside(pending, || Instant::now() + delay);
            }
        }
        // A log read again may end sooner; it keeps only its own entries.
        followed.kept.body.keep_through(head);
        let key_use = read.key_use;
        Ok((
            match read.broken {
                _ if conflict => Reading::Conflict { head },
                // Not the log's end: what the host did not serve. Said first,
                // also when an entry did not hold, so the window is told.
                _ if behind => Reading::Broken {
                    head,
                    why: Why::Behind,
                },
                Some(why) => Reading::Broken { head, why },
                None => Reading::Read { head },
            },
            key_use,
        ))
    }

    /// Reads `log` on through `members` until the host has no more or ends it
    /// with a `revoked`, as `asking` says. Keeps, when asked, the entries that
    /// held and the certificates that came with them, and what the host keeps
    /// beside the log.
    fn read_on(
        &self,
        kept: &Kept,
        keys: &OrganizationKeys,
        log: &mut MembershipLog,
        mut kept_with: Option<Keeping<'_>>,
        asking: Asking,
    ) -> Result<Pages, Failed> {
        let Asking {
            check,
            mut first,
            beside_after,
        } = asking;
        let joined = kept.joined();
        let organization = &joined.organization;
        let mut pages = Pages::default();
        let mut budget = SeenBudget::of(log);
        // When asked, the host serves again the entries from `check` to the
        // newest this log holds: a host without them, or with another entry
        // where this log has one, went back. The log takes those it holds as
        // held.
        let checked_to = log.head().seq;
        let check = check.filter(|_| checked_to > 0);
        let mut after = check.map_or(checked_to, |from| from.clamp(1, checked_to) - 1);
        let mut check = check.is_some();
        // The certificates kept already: one that comes again, as with
        // entries read again after a host was behind, is not kept twice.
        let mut have: HashSet<DeviceKey> = kept_with
            .as_ref()
            .map(|keeping| keeping.log.devices.iter().map(device_of).collect())
            .unwrap_or_default();
        for _ in 0..MAX_PAGES {
            let newest = log.head().seq;
            let asked = Query::Members {
                after,
                superseded_after: beside_after + pages.beside.len() as u64,
                limit: PAGE,
            };
            // A page this reading has from the host already comes first.
            let mut beside = Vec::new();
            let (entries, more, revoked) = if let Some(served) = first.take() {
                beside = served.beside;
                (served.entries, served.more, false)
            } else {
                match self.query::<Answer>(kept, &["members.v1"], &asked) {
                    Ok(Answered {
                        document: Answer::Members(page),
                        key_use,
                    }) => {
                        pages.key_use = heard(pages.key_use, Some(key_use));
                        let entries = page
                            .entries
                            .into_iter()
                            .map(|logged| (logged.entry, logged.device))
                            .collect::<Vec<_>>();
                        beside = page.superseded.into_iter().map(|kept| kept.entry).collect();
                        (entries, page.more, false)
                    }
                    Ok(Answered { key_use, .. }) => {
                        return Err(Failed {
                            error: ClientError::Frame,
                            key_use: Some(key_use),
                        });
                    }
                    // A removed device is told the log as far as its removal,
                    // beside the proof (11).
                    Err(failed) => match revocation(&failed) {
                        Some((removal, entries)) => {
                            // More only while entries lie between the last
                            // one and the removal.
                            let more = entries
                                .last()
                                .is_some_and(|last| last.statement.seq + 1 < removal.statement.seq);
                            pages.proof = Some(removal);
                            let entries = entries.into_iter().map(|entry| (entry, None)).collect();
                            (entries, more, true)
                        }
                        None => return Err(failed),
                    },
                }
            };
            // Each once, and no more than the core reads beside a log (rule
            // 5): a host that serves them again, or without end, gets nothing
            // more held for it.
            let room = MAX_BESIDE.saturating_sub(beside_after as usize + pages.beside.len());
            let fresh: Vec<LogEntry> = beside
                .iter()
                // None longer than the core takes: every other part of an
                // entry has a bound by its type.
                .filter(|entry| !too_long(entry))
                .filter(|entry| {
                    entry
                        .hash(organization)
                        .is_some_and(|hash| pages.beside_hashes.insert(hash))
                })
                .take(room)
                .cloned()
                .collect();
            let brought_beside = !fresh.is_empty();
            pages.beside.extend(fresh);
            // Certificates of devices that come again with entries the log
            // holds are taken too: one missed once is not missed for good.
            if let Some(keeping) = kept_with.as_mut() {
                for (entry, device) in &entries {
                    // Only for whom the entry let in, only one of theirs, and
                    // once for each this app lacks: a host gets nothing kept
                    // by serving entries again.
                    let (Some(person), Some(device)) = (let_in(entry), device) else {
                        continue;
                    };
                    let ours = entry
                        .hash(organization)
                        .is_some_and(|hash| log.hash_at(entry.statement.seq) == Some(hash));
                    if ours
                        && keeping.lacking.contains(&person)
                        && certifies(organization, keys, &person, device)
                    {
                        keeping.lacking.remove(&person);
                        if have.insert(device_of(device)) {
                            keeping.log.devices.push(device.clone());
                        }
                    }
                }
            }
            // A refusal's entries are the host's log as far as the removal: the
            // same check holds for them. One without the newest entry this log
            // holds leaves the check undone.
            if check {
                let differs = entries.iter().any(|(entry, _)| {
                    let seq = entry.statement.seq;
                    seq <= checked_to && entry.hash(&joined.organization) != log.hash_at(seq)
                });
                let reached = entries
                    .iter()
                    .any(|(entry, _)| entry.statement.seq == checked_to);
                let last = entries.last().map(|(entry, _)| entry.statement.seq);
                // More of what the log holds comes on the next page.
                let goes_on = last.filter(|&last| more && after < last && last < checked_to);
                if let Some(last) = goes_on.filter(|_| !differs && !reached) {
                    after = last;
                    continue;
                }
                if differs || !reached {
                    pages.short = true;
                    // A page asked from the first entry begins the host's log
                    // read from there; a refusal's is asked again, for its
                    // proof.
                    pages.served = (after == 0 && !revoked).then(|| Served {
                        entries: entries.clone(),
                        beside: beside.clone(),
                        more,
                    });
                    break;
                }
                check = false;
            }
            let read = budget.extend(log, joined, keys, entries.iter().map(|(entry, _)| entry));
            // Only the entries this reading took, once each, and the
            // certificates that came with them.
            let head = log.head().seq;
            if let Some(keeping) = kept_with.as_mut() {
                let held = &mut *keeping.log;
                let mut through = newest;
                for (entry, device) in entries {
                    let seq = entry.statement.seq;
                    let taken = seq == through + 1
                        && seq <= head
                        && entry
                            .hash(&joined.organization)
                            .is_some_and(|hash| log.hash_at(seq) == Some(hash));
                    if taken {
                        let theirs = let_in(&entry).zip(device).filter(|(person, device)| {
                            certifies(organization, keys, person, device)
                        });
                        if let Some((_, device)) = theirs {
                            if have.insert(device_of(&device)) {
                                held.devices.push(device);
                            }
                        }
                        held.entries.push(entry);
                        through = seq;
                    }
                }
            }
            if let Err(error) = read {
                pages.broken = Some(error);
                // Entries that do not hold decide nothing, and the proof that
                // came with them neither (11). Entries of another history, or
                // past a gap, are a host that went back: the log from its
                // first entry decides.
                let parted = matches!(
                    error,
                    Why::Entry(Broken::OutOfOrder { .. } | Broken::OtherHistory { .. })
                );
                if revoked && !parted {
                    pages.proof = None;
                    pages.revoked_broke = true;
                }
                break;
            }
            // Asked again only from further on: a host cannot keep it here. A
            // page that went no further than where it was asked from, and
            // brought nothing kept beside the log, ends the reading; one served
            // again up to the newest entry this log holds goes on when the host
            // has more.
            if !more || (head <= after && !brought_beside) {
                break;
            }
            after = head;
        }
        // A check the pages ran out before: the host did not show it has the
        // newest entry this log holds.
        if check {
            pages.short = true;
        }
        Ok(pages)
    }

    /// Starts the reading from the log kept beside the record, read again by
    /// the core's rules from the root key with what the record has seen: on
    /// first use, and again when another program saved it since. What it
    /// keeps is where a reading starts, never proof of who is in: until a
    /// reading in this process reaches the host's end, nothing is judged on
    /// it. A kept log that is not this app's is cleared alone, and the log is
    /// read from the host; nothing else is touched.
    fn start_from_kept(
        &self,
        kept: &Kept,
        keys: &OrganizationKeys,
        followed: &mut Followed,
    ) -> Result<(), Failed> {
        // Past the bound, this process reads on in memory: what it holds is
        // never swapped for the smaller log on disk.
        if followed.full {
            return Ok(());
        }
        let organizations = &self.organizations;
        // Read first: past here nothing returns before the log and its
        // entries are set together.
        let current = self.current_record(kept)?;
        // What this process holds: read on from it when it goes past what is
        // on disk, as after a save that failed, or a join that became an
        // organization.
        let held_before = std::mem::take(&mut followed.kept.body);
        // Not read now: this reading starts from the log as it is.
        if !followed.kept.load(organizations, kept).unwrap_or(false) {
            followed.kept.body = held_before;
            return Ok(());
        }
        if followed.kept.tampered {
            let _ = organizations.reset_chain(kept, Chain::Log);
            followed.kept = Chained::default();
            let _ = followed.kept.load(organizations, kept);
        }
        let as_held = followed.kept.body.take_on(held_before);
        let joined = current.joined();
        let progress = &joined.progress;
        // What the kept entries did is in the record already: they are read
        // again by the rules alone, past no budget.
        let mut log = MembershipLog::read_by(joined.person_key, progress.seen.clone());
        let entries = &followed.kept.body.entries;
        let read = log.extend(&joined.organization, &joined.root_key, keys, entries);
        let known = progress.head;
        let reaches = known == LogHead::START || log.hash_at(known.seq) == Some(known.hash);
        // The app's own history kept beside the log it follows: what another
        // history the host took lost is told again after a start, and a stop
        // between the cut and the record is finished by the next reading.
        let own_history = followed.kept.body.own_history();
        // Whether it holds by the rules, and reaches the record's newest entry.
        let (own_holds, own_reaches) = own_history.as_ref().map_or((false, false), |own| {
            let mut log = MembershipLog::read_by(joined.person_key, progress.seen.clone());
            let read = log.extend(&joined.organization, &joined.root_key, keys, &own.entries);
            let reaches = known == LogHead::START || log.hash_at(known.seq) == Some(known.hash);
            (read.is_ok(), read.is_ok() && reaches)
        });
        // A stop between the cut and the record: the record still follows the
        // app's own history, kept beside the log, and the next reading moves
        // it onto the one the log holds.
        let stopped = read.is_ok() && !reaches && own_holds && own_reaches;
        followed.own_beside = stopped;
        // What this process held as its own is the chain's again.
        followed.own = None;
        if stopped {
            followed.own = own_history;
        } else if read.is_err() || !reaches {
            // A kept log that does not read to its end with this build, or
            // does not reach the newest entry the record followed: its files
            // stay as they are, and the reading starts at the host's first
            // entry. Nothing is saved over them until a log reaches it.
            log = MembershipLog::read_by(joined.person_key, progress.seen.clone());
            followed.kept.body.keep_through(0);
        } else if own_holds {
            // What the history the app left last lost is told again after a
            // start, by the log it follows; what it gives the host goes by
            // what is pending after the next reading.
            followed.restored = lost_again(joined, keys, &progress.seen, &followed.kept.body);
        }
        followed.kept_short = !stopped && (read.is_err() || !reaches);
        // A stop after the kept log's link was written and before the rest
        // of the record: what the log shows, and its newest entry, are saved
        // at once.
        let mut began_with = progress.seen.clone();
        let head = log.head();
        if log.seen() != &began_with || (reaches && head != known) {
            let seen = log.seen().clone();
            // Nothing if another program saved since: its reading decides.
            let saved = organizations.update_progress(kept, |progress| {
                let current = progress.seen == began_with && progress.head == known;
                if current {
                    progress.seen = seen.clone();
                    if reaches {
                        progress.head = head;
                    }
                }
                current
            });
            if let Ok((_, true)) = saved {
                began_with = seen;
            }
        }
        followed.log = log;
        followed.beside_read = 0;
        followed.host_beside.clear();
        followed.began_with = began_with;
        // A reading in this process reached the host's end with these very
        // entries, as a join that became an organization: it holds still.
        followed.read_through &= as_held && read.is_ok() && reaches;
        Ok(())
    }

    /// What the host says of the organization and of this device there: its
    /// name, the device's standing, the newest entry of its log and what it
    /// speaks. All of it is the host's word.
    pub fn hello(&self, kept: &Kept) -> Result<Answered<Hello>, Failed> {
        let answered = self.query::<Answer>(kept, &[], &Query::Hello)?;
        match answered.document {
            Answer::Hello(hello) => Ok(Answered {
                document: *hello,
                key_use: answered.key_use,
            }),
            _ => Err(Failed {
                error: ClientError::Frame,
                key_use: Some(answered.key_use),
            }),
        }
    }

    /// The certificates of members' devices that came with the log so far.
    pub(super) fn devices(&self, kept: &Kept) -> Result<Vec<DeviceCertificate>, Failed> {
        let followed = self.followed(kept)?;
        let devices = lock(&followed).kept.body.devices.clone();
        Ok(devices)
    }

    /// The person keys of everyone the log this device follows has as gone.
    ///
    /// They are everyone the app saw go in any log it read, as the record
    /// keeps it, with what this process read since. Nothing until this
    /// process read the log: a first reading before would take everyone who
    /// left long ago for someone who just went.
    ///
    /// For a `first` reading, also nothing until a reading in this process
    /// reached the host's end: one that failed on a later page would take
    /// everyone who left in the entries it did not reach for someone who
    /// had not, and give them marks of nothing when they are read.
    pub(super) fn gone_keys(
        &self,
        kept: &Kept,
        first: bool,
    ) -> Result<Option<Vec<PublicKey>>, Failed> {
        let followed = self.followed(kept)?;
        let followed = lock(&followed);
        if followed.log_head() == 0 || (first && !followed.read_through) {
            return Ok(None);
        }
        Ok(Some(followed.log.seen().gone().copied().collect()))
    }

    /// What the app's sealed record of `kept` says, as a change it manages
    /// is judged by: the organization's name, and the membership log as this
    /// app followed it, with what it has seen. Only once a reading in this
    /// process reached the host's end, and with what the record has seen
    /// now: a rule judged on a log that stopped at a page that failed, or
    /// that does not know whom another program saw go, could let through
    /// what it should not. Reading the log again settles both. `then` gets
    /// a copy of the log as it stood, so the system's prompt it may wait on
    /// holds up no reading; the host judges the change again on its own log.
    pub(super) fn with_sealed_state<T>(
        &self,
        kept: &Kept,
        then: impl FnOnce(SealedState<'_>) -> T,
    ) -> Result<T, Failed> {
        debug_assert!(!kept.is_joining(), "a join manages nothing");
        let current = self.current_record(kept)?;
        let log = self
            .read_through(kept, &current, MembershipLog::clone)?
            .ok_or(ClientError::Unsignable)?;
        Ok(then(SealedState {
            name: &current.joined().name,
            log: &log,
        }))
    }

    /// Everyone the log this app followed let in, with their names and roles
    /// as it has them, and whether they are gone: by the log, or because
    /// this app saw them go. None until a reading in this process reached the
    /// host's end with what the record has seen now: who is in is never the
    /// host's word, nor a log that stopped short.
    pub fn people(&self, kept: &Kept) -> Result<Vec<Person>, Failed> {
        let current = self.current_record(kept)?;
        let people = self.read_through(kept, &current, people_of)?;
        Ok(people.unwrap_or_default())
    }

    /// Who is in by the log this app kept, while the host it follows is
    /// behind: for a window to show, and to say it may be out of date (the
    /// lead's ruling on #1402). Nothing is managed, signed or judged on it,
    /// and who is in as a fact still waits for a reading that reached the
    /// host's end. None when the app follows no host that is behind.
    pub fn people_kept(&self, kept: &Kept) -> Result<Option<Vec<Person>>, Failed> {
        let followed = self.followed(kept)?;
        let own = match lock(&followed).own.as_ref() {
            Some(own) => own.entries.clone(),
            None => return Ok(None),
        };
        let joined = kept.joined();
        let keys = self.organizations.keys(kept).map_err(ClientError::from)?;
        let current = self.current_record(kept)?;
        let seen = current.joined().progress.seen.clone();
        let mut log = MembershipLog::read_by(joined.person_key, seen);
        match log.extend(&joined.organization, &joined.root_key, &keys, &own) {
            Ok(_) => Ok(Some(people_of(&log))),
            Err(_) => Ok(None),
        }
    }

    /// What the record of `kept` holds now.
    pub(super) fn current_record(&self, kept: &Kept) -> Result<Kept, Failed> {
        Ok(self
            .organizations
            .current(kept)
            .map_err(ClientError::from)?)
    }

    /// `then` over the log this app followed, once a reading in this process
    /// reached the host's end with what `current`, the record, has seen now;
    /// nothing before. Reading the log again settles both.
    fn read_through<T>(
        &self,
        kept: &Kept,
        current: &Kept,
        then: impl FnOnce(&MembershipLog) -> T,
    ) -> Result<Option<T>, Failed> {
        let followed = self.followed(kept)?;
        let followed = lock(&followed);
        let current =
            followed.read_through && current.joined().progress.seen == followed.began_with;
        Ok(current.then(|| then(&followed.log)))
    }

    /// The log this app follows for `kept`, read with what the record has
    /// seen. Every client over one directory of records shares it.
    pub(super) fn followed(&self, kept: &Kept) -> Result<Arc<Mutex<Followed>>, Failed> {
        let mut logs = lock(&self.home.logs);
        if let Some(followed) = logs.get(kept.id()) {
            return Ok(Arc::clone(followed));
        }
        // What the record holds now, not what an older copy of it said: an
        // organization's, or a join's that reads the log before it is one.
        let current = self
            .organizations
            .current(kept)
            .map_err(ClientError::from)?;
        let joined = current.joined();
        let followed = Arc::new(Mutex::new(Followed {
            log: MembershipLog::read_by(joined.person_key, joined.progress.seen.clone()),
            kept: Chained::default(),
            full: false,
            began_with: joined.progress.seen.clone(),
            read_through: false,
            asked_devices: false,
            own: None,
            sending: None,
            restored: None,
            decisions: 0,
            kept_short: false,
            own_beside: false,
            beside_read: 0,
            host_beside: HashSet::new(),
            decided_on: None,
            refused_beside: HashSet::new(),
            aside_refused: false,
            host_kept: 0,
            gives: HashMap::new(),
            beside_partial: false,
        }));
        logs.insert(kept.id().to_owned(), Arc::clone(&followed));
        Ok(followed)
    }

    /// Whether `log` shows this person's own leave while this device keeps
    /// the leave it signed noted: the host took it, and it ends here as a
    /// removal does. Only then: a leave it once signed and no longer keeps
    /// is no reason to drop anything (`Trust::was_removed`).
    fn left_in(&self, kept: &Kept, log: &MembershipLog, me: &PersonRef) -> bool {
        log.person(&me.principal).is_some_and(|logged| {
            &logged.member.person() == me && matches!(logged.gone, Some(Gone::Left { .. }))
        }) && self.organizations.noted(Note::Leaving, kept.id())
    }

    /// The organization is forgotten on this device at the person's word,
    /// with nothing sent: as `gone`, and a leave it noted goes too.
    pub(super) fn forget(&self, kept: &Kept) -> Result<(), Failed> {
        self.gone(kept)?;
        let _ = self.organizations.unnote(Note::Leaving, kept.id());
        Ok(())
    }

    /// The organization is gone for this device by the person's own doing:
    /// they left it, or deleted the one this computer hosted. It goes as a
    /// removal the log shows goes, with what the log this app followed saw.
    pub(super) fn gone(&self, kept: &Kept) -> Result<(), Failed> {
        let followed = lock(&self.home.logs).get(kept.id()).cloned();
        let seen = match followed {
            Some(followed) => lock(&followed).log.seen().clone(),
            None => kept.joined().progress.seen.clone(),
        };
        self.drop_organization(kept, seen)
    }

    /// The organization is gone for this device. The decision and what the
    /// reading that made it saw are sealed in one write, before anything is
    /// dropped; then the record drops its keys and itself.
    fn drop_organization(&self, kept: &Kept, seen: Seen) -> Result<(), Failed> {
        // A join that sees itself removed ends, and stays the link's: its
        // record is kept until the link could open nothing (D0 5.2).
        if kept.is_joining() {
            self.organizations
                .end_joining(
                    kept.id(),
                    "removed",
                    |joining| !matches!(joining.stage, super::join::Stage::Ended { .. }),
                    |progress| progress.seen = seen,
                )
                .map_err(ClientError::from)?;
            lock(&self.home.logs).remove(kept.id());
            return Ok(());
        }
        // What the reading saw is kept beside the decision, unless the
        // record cannot hold it: then the record forgets with what it held.
        // A forgotten record's progress is never read again.
        match self
            .organizations
            .forget_with(kept, |progress| progress.seen = seen)
        {
            Err(super::record::RecordError::Invalid("size")) => self.organizations.forget(kept),
            done => done,
        }
        .map_err(ClientError::from)?;
        lock(&self.home.logs).remove(kept.id());
        lock(&self.home.conversations).remove(kept.id());
        lock(&self.home.held).remove(kept.id());
        lock(&self.home.pending).remove(kept.id());
        lock(&self.home.silence).remove(kept.id());
        Ok(())
    }
}

/// Who `entry` let in, when it let anyone in.
pub(super) fn let_in(entry: &LogEntry) -> Option<LetIn> {
    match &entry.statement.change {
        Change::Member { member, .. } => Some((member.principal.clone(), member.person_key)),
        _ => None,
    }
}

/// Whether `device` is the certificate of a device of `person`'s: in their
/// name, and signed with their key.
pub(super) fn certifies(
    organization: &OrgId,
    keys: &OrganizationKeys,
    person: &LetIn,
    device: &DeviceCertificate,
) -> bool {
    device.statement.principal == person.0 && device.holds(organization, &person.1, keys)
}

/// The people `held` let in who are in by `log`, and of whose devices it
/// holds no certificate that is theirs; with the number of the first entry
/// that let one of them in.
fn lacking_people(
    held: &KeptLog,
    log: &MembershipLog,
    organization: &OrgId,
    keys: &OrganizationKeys,
) -> (Option<u64>, HashSet<LetIn>) {
    let mut by_principal: HashMap<&PrincipalId, Vec<&DeviceCertificate>> = HashMap::new();
    for device in &held.devices {
        by_principal
            .entry(&device.statement.principal)
            .or_default()
            .push(device);
    }
    let (mut first, mut looked, mut lacking) = (None, HashSet::new(), HashSet::new());
    for entry in &held.entries {
        let Some(person) = let_in(entry) else {
            continue;
        };
        let in_log = log
            .person(&person.0)
            .is_some_and(|there| there.is_in() && there.member.person_key == person.1);
        if !in_log || !looked.insert(person.clone()) {
            continue;
        }
        let has = by_principal.get(&person.0).is_some_and(|devices| {
            devices
                .iter()
                .any(|device| certifies(organization, keys, &person, device))
        });
        if !has {
            first.get_or_insert(entry.statement.seq);
            lacking.insert(person);
        }
    }
    (first, lacking)
}

/// Whether `proof` follows the log: its next entry, naming the log's newest
/// one before it. Only such a proof is one (D0 11 rule 3); a gap is none.
fn follows(log: &MembershipLog, proof: &LogEntry) -> bool {
    let head = log.head();
    proof.statement.seq == head.seq + 1 && proof.statement.prev == head.hash
}

/// The proof and the entries of a `revoked` refusal, when that is what
/// `failed` is.
pub(super) fn revocation(failed: &Failed) -> Option<(LogEntry, Vec<LogEntry>)> {
    let ClientError::Refused(document) = &failed.error else {
        return None;
    };
    match serde_json::from_value::<Refusal>(Value::clone(document)).ok()? {
        Refusal::Revoked { proof, entries } => Some((*proof, entries)),
        _ => None,
    }
}

#[cfg(test)]
#[path = "membership_tests.rs"]
mod tests;
