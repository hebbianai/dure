//! What this device keeps about each team organization it belongs to: who
//! the host is, which key everything is checked against, who this device is
//! there, and how far it has read.
//!
//! This is trusted state (contract D0, 2.2). The pins are set once, when the
//! device joins or creates the organization, and never change after; only
//! the progress moves. Every record is sealed (`seal.rs`), and one whose
//! seal does not hold opens no keys, so the app signs nothing for it and
//! deletes nothing on its account. A record this build can't read is
//! reported, never skipped: losing it loses the workspace on this device.
//!
//! Records are filed under a name the app makes, never under the `OrgId`,
//! which a host chooses.

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

use dure_team::conversation::check_called;
use dure_team::id::{DeviceId, KeystoreClass, OrgId, PrincipalId};
use dure_team::identity::{KeyUses, LogHead, PublicKey, Seen};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::join::{Joining, Stage};
use super::join_record::Invites;
use super::keys::{KeysError, OrganizationKeys};
use super::keystore::{Class, Item, Keystore, KeystoreError};
use super::seal::{Covered, Seal, Unsealed};

/// The file format's own version. Another one is left as it is.
const VERSION: u32 = 10;

/// The versions this build reads. A record of version 2 has no `seen`: what
/// it read as nothing seen. A build that writes 2 does not read 3, so it
/// never writes a record without what this one saw. Version 4 has the
/// memory's link and not the unsent changes': a build that writes 4 does
/// not read 5, so it never drops their link. Version 5 has no name: a build
/// that writes 5 does not read 6, so it never drops it. Version 6 has no
/// owner's invites: a build that writes 6 does not read 7, so it never drops
/// the joins an owner answered (D0 4.7). Version 7 has no join this device
/// runs: a build that writes 7 does not read 8, so it never forgets one
/// unseen. Version 8 has no silence of the host: a build that writes 8 does
/// not read 9, so it never drops since when the host has not answered.
/// Version 9 keeps no membership log: a build that writes 9 does not read
/// 10, so it never drops the log's link; a record of 9 reads the log from
/// the host once, and keeps it from then on.
const READABLE: [u32; 9] = [2, 3, 4, 5, 6, 7, 8, 9, VERSION];

/// The most a record file is read for: the contract's largest frame.
const MAX_RECORD_BYTES: u64 = 4 * 1024 * 1024;

#[path = "held_files.rs"]
mod held_files;
pub(super) use held_files::{Chain, HeldAt, HeldKey, HeldRead, Saving};
#[cfg(test)]
pub(super) use held_files::{MAX_BASE_BYTES, MAX_LESSON_BYTES};

/// The most a sweep mark is read for: a generation's digits.
const MAX_MARK_BYTES: u64 = 32;

/// The most a note is read for: a founding's keys, or a signed leave.
const MAX_NOTE_BYTES: u64 = 64 * 1024;

/// What a note beside the records is about, by its file's extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Note {
    /// A founding this device began and has not finished or undone.
    Founding,
    /// A leave this device signed, under the record's id, until the host
    /// took it and the organization is gone here.
    Leaving,
}

/// A note held by the work it notes: while held, nothing settles it, in
/// this process or another over the same records. Let go when dropped.
pub(super) struct NoteHold {
    held: Vec<(PathBuf, std::fs::File)>,
}

impl Drop for NoteHold {
    fn drop(&mut self) {
        // Gone before the lock is let go: whoever opens it next holds anew.
        for (path, _) in &self.held {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Note {
    fn extension(self) -> &'static str {
        match self {
            Self::Founding => "founding",
            Self::Leaving => "leaving",
        }
    }
}

/// One organization this device belongs to.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Joined {
    pub organization: OrgId,
    /// What the organization is called, as this app took it in when it
    /// created or joined it: the name the system's prompts give it. Empty in
    /// a record kept before the name was, where they give its id instead.
    #[serde(default)]
    pub name: String,
    pub host: Host,
    /// The person key of whoever created the organization: the root of
    /// everything this device verifies there. A member pins it from the
    /// invite link, the creator at create.
    pub root_key: PublicKey,
    /// Who this device's person is in the organization.
    pub principal: PrincipalId,
    /// This device, as the host named it.
    pub device: DeviceId,
    pub person_key: PublicKey,
    pub device_key: PublicKey,
    /// Where the two private keys are kept, as the device certificate says.
    pub keystore_class: KeystoreClass,
    /// The invites this device's person made, with the join each answered
    /// (D0 4.7). Only `join_record.rs` changes them.
    #[serde(default)]
    pub invites: Invites,
    pub progress: Progress,
}

/// Where the organization's host is reached, and the certificate that proves
/// it is that host.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    /// The relay both ends dial, as `host:port`.
    pub relay_endpoint: String,
    /// The name the host registered with that relay.
    pub server_id: String,
    /// The SHA-256 of the host's certificate, as `SHA256:<43 characters>`.
    pub fingerprint: String,
}

/// What moves while the device takes part.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Progress {
    /// What it knows of how often its device key proved itself.
    pub uses: KeyUses,
    /// How often the host's count showed the key used somewhere else. It
    /// only rises: the app says so once, and keeps the record (D0 3.2).
    pub noticed: u64,
    /// How many of those the person was told.
    pub told: u64,
    /// What this app has seen of the organization's membership, in every
    /// log it read (D0 4.1). It only grows, and it is read with every log
    /// the app reads from then on.
    pub seen: Seen,
    /// The newest entry of the log this app followed. A host whose log does
    /// not reach it, or has another entry there, shows less than this app
    /// saw: its reading is not the log's end.
    pub head: LogHead,
    /// The newest link of the memory kept beside the record: how many saves
    /// it had, and the tag of the last. A memory whose chain does not reach
    /// it, or reaches one past it when a save stopped between the memory and
    /// the record, is not this app's memory now.
    pub held: HeldMark,
    /// The newest link of the changes sent and not yet answered, kept apart
    /// from the memory: clearing the memory never clears them.
    pub pending: HeldMark,
    /// The newest link of the membership log this app verified, kept apart
    /// from both (`kept_log.rs`). It goes with `head` and `seen` in one
    /// write.
    pub log: HeldMark,
    /// Since when, in ms, the host has not answered: from the first time it
    /// was silent after an answer, until it answers. Written only when that
    /// changes. Forgetting the organization here goes by it, together with
    /// a silence heard lately (`commands::stranded`).
    pub silent_since: Option<u64>,
}

/// A link of the memory's chain (`held_files.rs`): its count and its tag.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HeldMark {
    pub count: u64,
    pub tag: String,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            uses: KeyUses::default(),
            noticed: 0,
            told: 0,
            seen: Seen::default(),
            head: LogHead::START,
            held: HeldMark::default(),
            pending: HeldMark::default(),
            log: HeldMark::default(),
            silent_since: None,
        }
    }
}

impl Progress {
    /// Uses somewhere else that the person was not told of yet.
    pub fn untold(&self) -> u64 {
        self.noticed.saturating_sub(self.told)
    }
}

impl Joined {
    /// Whether this device founded the organization: its own person key is
    /// the organization's root. Only `hosting::found` makes such a record,
    /// and a joined record's root is its founder's key, never its own.
    ///
    /// Once a founder can add a second device (device-add), that device's
    /// record will be one too without hosting here. What deletes on this
    /// computer already requires the record's host to be this hub, by its
    /// fingerprint (`founded_at`); keep that so (#1422). What forgets one
    /// founded at another hub identity at once (`commands::stranded`) must
    /// then also require that this computer once hosted it, under an
    /// identity its hub had before: another device's founding is not this
    /// computer's to forget.
    pub fn founded_here(&self) -> bool {
        self.root_key == self.person_key
    }

    /// Whether this device founded the organization at the hub whose
    /// fingerprint is `hub`: what that hub's deleting or undoing may forget
    /// here. One founded at another hub (another channel's backend, or this
    /// one before it started over) is that hub's.
    pub fn founded_at(&self, hub: &str) -> bool {
        self.founded_here() && self.host.fingerprint == hub
    }

    /// A record this keystore can keep: its keys are kept here, and it
    /// names a host and two different keys.
    fn check(&self, keystore: &Keystore) -> Result<(), RecordError> {
        let keys = [&self.person_key, &self.device_key];
        checked(&self.host, keys, &self.keystore_class, keystore)?;
        // The system's prompts show the name: one they could not show is
        // never kept. Empty stands for none.
        if !self.name.is_empty() && check_called(&self.name).is_err() {
            return Err(RecordError::Invalid("name"));
        }
        Ok(())
    }
}

/// What every record must say: a host, two different keys, and a class this
/// keystore keeps.
fn checked(
    host: &Host,
    [person_key, device_key]: [&PublicKey; 2],
    class: &KeystoreClass,
    keystore: &Keystore,
) -> Result<(), RecordError> {
    if host.relay_endpoint.is_empty() || host.server_id.is_empty() {
        return Err(RecordError::Invalid("host"));
    }
    if !dure_hub_protocol::fingerprint::is_fingerprint(&host.fingerprint) {
        return Err(RecordError::Invalid("fingerprint"));
    }
    if person_key == device_key {
        return Err(RecordError::Invalid("keys"));
    }
    if Class::named(class) != Some(keystore.class()) {
        return Err(RecordError::Invalid("keystoreClass"));
    }
    Ok(())
}

impl Joined {
    /// Kept the way every record is: see [`Organizations::add`].
    fn kept(self, id: String, generation: u64) -> Kept {
        Kept {
            id,
            generation,
            joined: self,
            joining: false,
        }
    }
}

/// A record whose seal held when it was read or written. Only
/// [`Organizations`] makes one, and only one opens the keys it names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Kept {
    id: String,
    generation: u64,
    joined: Joined,
    /// A join this device runs, named by its host: it says hello and reads
    /// whether it was let in, and nothing else reaches it (`join.rs`).
    joining: bool,
}

impl Kept {
    /// The name this app filed the record under.
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn joined(&self) -> &Joined {
        &self.joined
    }

    /// Whether this is a join this device runs, not an organization it
    /// belongs to.
    pub fn is_joining(&self) -> bool {
        self.joining
    }
}

/// A join this device runs, as its sealed record has it (`join.rs`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JoiningRecord {
    id: String,
    generation: u64,
    joining: Joining,
}

impl JoiningRecord {
    /// The name this app filed the record under: the join's own, never the
    /// host's.
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn joining(&self) -> &Joining {
        &self.joining
    }

    /// The device as its host named it, for saying hello: only once it did.
    pub fn kept(&self) -> Option<Kept> {
        let named = self.joining.named()?;
        let joining = &self.joining;
        Some(Kept {
            id: self.id.clone(),
            generation: self.generation,
            joined: Joined {
                organization: joining.organization.clone(),
                // As the person saw it when they chose to join (K2's field).
                name: joining.organization_name.clone(),
                host: joining.host.clone(),
                root_key: joining.root_key,
                principal: named.principal.clone(),
                device: named.device.clone(),
                person_key: joining.person_key,
                device_key: joining.device_key,
                keystore_class: joining.keystore_class.clone(),
                invites: Invites::default(),
                progress: joining.progress.clone(),
            },
            joining: true,
        })
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum RecordError {
    /// This device already holds the organization.
    Exists,
    /// This device has no record of it.
    Missing,
    /// Another version of Dure wrote it. It stays as it is.
    Version(u32),
    /// It was kept under another keystore class than this build's. Checking
    /// it would read another build's keystore item, so it is not read.
    OtherBuild,
    /// The trusted state failed its check: the record was changed, or put
    /// back from an older copy, or its seal is gone.
    Tampered,
    /// The file names another record than the one it is filed as.
    Misplaced,
    /// A field no host or device could have given.
    Invalid(&'static str),
    /// Not a record this version reads.
    Unreadable(String),
    Keystore(KeystoreError),
    Io(String),
    /// Another program saved the memory beside the record since this one
    /// read it: it reads it again.
    Stale,
    /// The record holds something else than when it was read: a join that
    /// became an organization, or one this device gave up.
    Changed,
}

impl fmt::Display for RecordError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exists => formatter.write_str("this device already holds the organization"),
            Self::Stale => formatter.write_str("the memory was saved by another program since"),
            Self::Changed => formatter.write_str("the record changed since it was read"),
            Self::Missing => formatter.write_str("this device has no record of the organization"),
            Self::Version(version) => {
                write!(
                    formatter,
                    "the record is of version {version}, which this Dure doesn't read"
                )
            }
            Self::OtherBuild => formatter.write_str("the record was made by another build of Dure"),
            Self::Tampered => formatter.write_str("the workspace's trusted state failed its check"),
            Self::Misplaced => formatter.write_str("the record is filed under another name"),
            Self::Invalid(field) => write!(formatter, "the record's {field} is not valid"),
            Self::Unreadable(error) | Self::Io(error) => formatter.write_str(error),
            Self::Keystore(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for RecordError {}

fn io(error: impl fmt::Display) -> RecordError {
    RecordError::Io(error.to_string())
}

fn unreadable(error: impl fmt::Display) -> RecordError {
    RecordError::Unreadable(error.to_string())
}

/// Whether the device keeps a record, or has forgotten it. A forget is a
/// generation of the record like any write, under the seal, so nothing but
/// the app's own decision makes it drop one.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Kept,
    /// A join this device runs: not an organization it belongs to yet.
    Joining,
    /// What is left of it is dropped by the next write.
    Forgotten,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::Joining => "joining",
            Self::Forgotten => "forgotten",
        }
    }
}

/// What a record holds: an organization this device belongs to, or a join it
/// runs. Each reads only as itself: a join has a random and a stage, and an
/// organization a principal and a device.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
enum Body {
    Joined(Box<Joined>),
    Joining(Box<Joining>),
}

impl Body {
    fn class(&self) -> &KeystoreClass {
        match self {
            Self::Joined(joined) => &joined.keystore_class,
            Self::Joining(joining) => &joining.keystore_class,
        }
    }

    fn keys(&self) -> [&PublicKey; 2] {
        match self {
            Self::Joined(joined) => [&joined.person_key, &joined.device_key],
            Self::Joining(joining) => [&joining.person_key, &joining.device_key],
        }
    }

    fn check(&self, keystore: &Keystore) -> Result<(), RecordError> {
        match self {
            Self::Joined(joined) => joined.check(keystore),
            Self::Joining(joining) => {
                let keys = [&joining.person_key, &joining.device_key];
                checked(&joining.host, keys, &joining.keystore_class, keystore)?;
                // Shown in the system's prompt that confirms the join, and
                // kept as the workspace's once it is joined.
                if check_called(&joining.organization_name).is_err() {
                    return Err(RecordError::Invalid("name"));
                }
                Ok(())
            }
        }
    }
}

/// One generation of one record, whatever it holds.
#[derive(Clone, Debug)]
struct Record {
    id: String,
    generation: u64,
    body: Body,
}

impl Record {
    fn of(kept: &Kept) -> Self {
        Self {
            id: kept.id.clone(),
            generation: kept.generation,
            body: Body::Joined(Box::new(kept.joined.clone())),
        }
    }

    fn joining(record: &JoiningRecord) -> Self {
        Self {
            id: record.id.clone(),
            generation: record.generation,
            body: Body::Joining(Box::new(record.joining.clone())),
        }
    }
}

/// The file as written. Its version comes first, so another version is known
/// before anything else in it is read. `joined` stays the bytes the seal
/// covers.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    version: u32,
    id: String,
    generation: u64,
    state: State,
    joined: Box<RawValue>,
    /// The seal's tag over `joined` and `state`, as this generation of this
    /// record.
    seal: String,
}

/// A record whose seal held, in the state its file says.
struct Opened {
    record: Record,
    state: State,
}

/// Where one record is, where its next generation waits, and its mark: its
/// seals may be swept once it has no file. A record is marked while it has a
/// seal and may have no file: from before an add makes its seal until its
/// staged file is written, and while a forgotten record is dropped.
struct Files {
    current: PathBuf,
    next: PathBuf,
    mark: PathBuf,
    /// What the app remembers of the messages it verified (D0 8.3): the
    /// base, and the journal of the saves since.
    held: PathBuf,
    journal: PathBuf,
    /// The changes sent and not yet answered (`pending.rs`): the base, and
    /// the journal of the saves since.
    pending: PathBuf,
    pending_journal: PathBuf,
    /// The membership log this app verified (`kept_log.rs`): the base, and
    /// the journal of the saves since.
    log: PathBuf,
    log_journal: PathBuf,
}

#[derive(Clone, Copy)]
enum Lock {
    Read,
    Write,
}

/// The records of one app home, sealed in its keystore.
///
/// A write is staged beside its record, sealed with a new item of the next
/// generation; then the item of the generation before is deleted; then the
/// staged file takes the record's place. That deletion is when the write
/// happens. Before it the record is the older file; after it only the staged
/// one holds, and the next read finishes the write before anything reads the
/// record. So no older copy holds once a write has happened, whatever stops
/// in between. Forgetting a record is such a write too.
///
/// One write at a time, also across processes: a lock file in the
/// directory orders them, and reads wait for a write to end.
#[derive(Clone, Debug)]
pub struct Organizations {
    directory: PathBuf,
    keystore: Keystore,
}

/// Where the records are, in the app home's `team` folder.
pub(super) const RECORDS: &str = "organizations";

/// Where a release that keeps keys in the data-protection keychain keeps its
/// records.
const PROTECTED_RECORDS: &str = "organizations-protected";

impl Organizations {
    pub fn new(app_root: &Path, keystore: Keystore) -> Self {
        // A release that keeps keys in the data-protection keychain keeps its
        // records apart (#1441). Both keychains have the class `os_bound`,
        // and neither holds the other's seals, so a record of one is never
        // read by the other, or held against an organization it joins.
        let folder = if keystore.protected() {
            PROTECTED_RECORDS
        } else {
            RECORDS
        };
        Self {
            directory: app_root.join("team").join(folder),
            keystore,
        }
    }

    /// Where the records are.
    pub(super) fn directory(&self) -> &Path {
        &self.directory
    }

    /// The keystore the records are sealed in, and a join's keys are made in.
    pub(super) fn keystore(&self) -> &Keystore {
        &self.keystore
    }

    /// Keeps the record of an organization this device just joined or
    /// created. An organization it already holds is never replaced: its id
    /// is the host's choice, and the keys made for it stay with the first.
    pub fn add(&self, joined: Joined) -> Result<Kept, RecordError> {
        joined.check(&self.keystore)?;
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        if self.holds(&joined.organization)? {
            return Err(RecordError::Exists);
        }
        let kept = next(new_id()?, 1, &joined)?;
        self.add_record(&Record::of(&kept), State::Kept)?;
        Ok(kept)
    }

    /// Keeps a join this device starts, before anything of it goes out: its
    /// link is spent from here (D0 5.2). An organization it already holds or
    /// joins is never joined again.
    pub fn add_joining(&self, joining: Joining) -> Result<JoiningRecord, RecordError> {
        // Only a join that starts: everything after is written by the join
        // itself, as it goes.
        let fresh = joining.stage == Stage::Made
            && !(joining.admitted || joining.matched || joining.dismissed || joining.route_changed);
        if !fresh {
            return Err(RecordError::Invalid("joining"));
        }
        let body = Body::Joining(Box::new(joining.clone()));
        body.check(&self.keystore)?;
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        if self.holds_beside_ended_joins(&joining.organization)? {
            return Err(RecordError::Exists);
        }
        let record = JoiningRecord {
            id: new_id()?,
            generation: 1,
            joining,
        };
        self.add_record(&Record::joining(&record), State::Joining)?;
        Ok(record)
    }

    /// Writes the first generation of a new record, marked until it has a
    /// file.
    fn add_record(&self, record: &Record, state: State) -> Result<(), RecordError> {
        let files = self.files(&record.id)?;
        self.mark(&files, record.generation)?;
        crash_point("marked");
        if let Err(error) = self.stage(record, state) {
            self.unstage(record);
            return Err(error);
        }
        // It has a file from here: the next write would keep it anyway.
        let _ = remove(&files.mark);
        crash_point("added");
        self.place(record);
        Ok(())
    }

    /// The joins this device runs, in the order of their names. One that
    /// can't be read, or fails its check, is left out: nothing of it is
    /// shown, sent or dropped.
    pub fn joinings(&self) -> Result<Vec<JoiningRecord>, RecordError> {
        let Some(_lock) = self.lock(Lock::Read)? else {
            return Ok(Vec::new());
        };
        Ok(self
            .ids()?
            .iter()
            .filter_map(|id| joining(self.read(id).ok()?))
            .collect())
    }

    /// The join filed as `id`, as it is now.
    pub fn find_joining(&self, id: &str) -> Result<JoiningRecord, RecordError> {
        let _lock = self.lock(Lock::Read)?;
        joining(self.read(id)?).ok_or(RecordError::Missing)
    }

    /// Changes a join this device runs, from the record as it is kept now and
    /// under the lock, as the next generation. One that became an
    /// organization, or was given up, since is not changed.
    pub fn update_joining<T>(
        &self,
        record: &JoiningRecord,
        still: impl FnOnce(&Joining) -> bool,
        change: impl FnOnce(&mut Joining) -> T,
    ) -> Result<(JoiningRecord, T), RecordError> {
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        let mut current = joining(self.read(&record.id)?).ok_or(RecordError::Changed)?;
        // Only from the stage the caller expects: a join that ended, or went
        // on, since is not changed from under it.
        if !still(&current.joining) {
            return Err(RecordError::Changed);
        }
        let changed = change(&mut current.joining);
        let next = JoiningRecord {
            generation: current.generation + 1,
            ..current
        };
        self.write(&Record::joining(&next), State::Joining, next.generation - 1)?;
        self.place(&Record::joining(&next));
        Ok((next, changed))
    }

    /// Makes a join this device ran an organization it belongs to, in one
    /// sealed write: as the host named it, with what the join kept of its
    /// keys and progress (D0 5.5). Only a named join is made one.
    pub fn promote(&self, record: &JoiningRecord) -> Result<Kept, RecordError> {
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        let current = joining(self.read(&record.id)?).ok_or(RecordError::Changed)?;
        // Both conditions of 5.5, asked of the record as it is under the
        // write: condition 1 on a join answered and revealed, and the match
        // the person said.
        let joined = &current.joining;
        let both = joined.admitted
            && joined.matched
            && matches!(joined.stage, Stage::Answered { revealed: true, .. });
        if !both {
            return Err(RecordError::Changed);
        }
        let named = current.kept().ok_or(RecordError::Changed)?;
        let kept = next(named.id, current.generation + 1, &named.joined)?;
        self.write(&Record::of(&kept), State::Kept, current.generation)?;
        self.place(&Record::of(&kept));
        Ok(kept)
    }

    /// Gives up a join this device runs and drops its keys: the person
    /// cancelled, the inviter refused, or the host was silent before this
    /// device's certificate held (D0 5.5).
    pub fn forget_joining(&self, record: &JoiningRecord) -> Result<(), RecordError> {
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        let current = joining(self.read(&record.id)?).ok_or(RecordError::Changed)?;
        // Only the join as the caller saw it: one whose three frames went on
        // meanwhile is not forgotten from under them.
        if current.joining.stage != record.joining.stage {
            return Err(RecordError::Changed);
        }
        let forgotten = JoiningRecord {
            generation: current.generation + 1,
            ..current
        };
        let forgotten = Record::joining(&forgotten);
        self.write(&forgotten, State::Forgotten, forgotten.generation - 1)?;
        self.place(&forgotten);
        let _ = self.drop_forgotten(&forgotten);
        Ok(())
    }

    /// Ends a join this device runs, while `still` holds for it as it is now:
    /// kept as ended for `reason`, with `change` made to its progress, and
    /// then its keys are dropped (D0 5.5). A stop in between leaves an ended
    /// join, whose keys the next look at it drops; never keys a join that
    /// goes on needs gone.
    pub fn end_joining(
        &self,
        id: &str,
        reason: &str,
        still: impl FnOnce(&Joining) -> bool,
        change: impl FnOnce(&mut Progress),
    ) -> Result<JoiningRecord, RecordError> {
        let ended = {
            let _lock = self.lock(Lock::Write)?;
            self.tidy();
            let current = joining(self.read(id)?).ok_or(RecordError::Changed)?;
            if !still(&current.joining) {
                return Err(RecordError::Changed);
            }
            let mut ended = JoiningRecord {
                generation: current.generation + 1,
                ..current
            };
            ended.joining.stage = Stage::Ended {
                reason: reason.to_owned(),
            };
            change(&mut ended.joining.progress);
            self.write(
                &Record::joining(&ended),
                State::Joining,
                ended.generation - 1,
            )?;
            self.place(&Record::joining(&ended));
            ended
        };
        crash_point("ended");
        self.drop_joining_keys(&ended)?;
        Ok(ended)
    }

    /// Drops the keys made for a join that ended. Keys already gone are.
    pub fn drop_joining_keys(&self, record: &JoiningRecord) -> Result<(), RecordError> {
        if !matches!(record.joining.stage, Stage::Ended { .. }) {
            return Err(RecordError::Changed);
        }
        for key in [&record.joining.person_key, &record.joining.device_key] {
            self.keystore
                .remove(Item::Key(key))
                .map_err(RecordError::Keystore)?;
        }
        Ok(())
    }

    /// Every record this device keeps, in the order of their names. One
    /// that can't be read, or fails its check, is in the list as its error.
    pub fn list(&self) -> Result<Vec<Result<Kept, RecordError>>, RecordError> {
        let Some(_lock) = self.lock(Lock::Read)? else {
            return Ok(Vec::new());
        };
        Ok(self
            .ids()?
            .iter()
            .filter_map(|id| kept(self.read(id)))
            .collect())
    }

    /// The record `kept` names as it holds now: the organization's, or the
    /// join's, once its host named the device. One that changed state since
    /// is not the same record.
    pub fn current(&self, kept: &Kept) -> Result<Kept, RecordError> {
        if kept.joining {
            self.find_joining(&kept.id)?
                .kept()
                .ok_or(RecordError::Changed)
        } else {
            self.find(&kept.joined.organization)?
                .ok_or(RecordError::Missing)
        }
    }

    /// The record of `organization`, compared byte for byte. A record that
    /// fails its check is that error if one of its files names the
    /// organization.
    pub fn find(&self, organization: &OrgId) -> Result<Option<Kept>, RecordError> {
        let Some(_lock) = self.lock(Lock::Read)? else {
            return Ok(None);
        };
        for id in self.ids()? {
            match kept(self.read(&id)) {
                Some(Ok(kept)) if kept.joined.organization == *organization => {
                    return Ok(Some(kept));
                }
                Some(Err(error)) if self.names(&id, organization)? => return Err(error),
                _ => {}
            }
        }
        Ok(None)
    }

    /// The keys a record names, if this build keeps keys of their class.
    pub fn keys(&self, kept: &Kept) -> Result<OrganizationKeys, KeysError> {
        let joined = &kept.joined;
        OrganizationKeys::open(
            &self.keystore,
            &joined.keystore_class,
            joined.person_key,
            joined.device_key,
        )
    }

    /// Changes how far the device has come, from the record as it is kept
    /// now and under the lock, so two changes are never one lost in the
    /// other. The pins stay as they were added. Gives the record as written
    /// and what `change` returned.
    pub fn update_progress<T>(
        &self,
        kept: &Kept,
        change: impl FnOnce(&mut Progress) -> T,
    ) -> Result<(Kept, T), RecordError> {
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        // In the state it is in now: a join's hellos are counted as an
        // organization's are, and a record that changed state since is not
        // written back as it was.
        let Opened { record, state } = self.read(&kept.id)?;
        match (state, record.body) {
            (State::Kept, Body::Joined(mut joined)) if !kept.joining => {
                let changed = change(&mut joined.progress);
                let next = next(record.id, record.generation + 1, &joined)?;
                self.write(&Record::of(&next), State::Kept, record.generation)?;
                self.place(&Record::of(&next));
                Ok((next, changed))
            }
            (State::Joining, Body::Joining(mut joining)) if kept.joining => {
                // Only a join its host named, and that goes on, says hello:
                // refused before anything is written.
                if joining.named().is_none() {
                    return Err(RecordError::Changed);
                }
                let changed = change(&mut joining.progress);
                let next = JoiningRecord {
                    id: record.id,
                    generation: record.generation + 1,
                    joining: *joining,
                };
                let kept = next.kept().ok_or(RecordError::Changed)?;
                self.write(&Record::joining(&next), State::Joining, record.generation)?;
                self.place(&Record::joining(&next));
                Ok((kept, changed))
            }
            (State::Forgotten, _) => Err(RecordError::Missing),
            _ => Err(RecordError::Changed),
        }
    }

    /// Changes the invites this device's person made, as [`Self::update_progress`]
    /// changes how far it came: from the record as it is kept now, under the
    /// lock, as the next generation. Nothing that depends on the change is
    /// sent before it returns.
    pub fn update_invites<T>(
        &self,
        kept: &Kept,
        change: impl FnOnce(&mut Invites) -> T,
    ) -> Result<(Kept, T), RecordError> {
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        let current = self.open(&kept.id)?;
        let mut joined = current.joined;
        let changed = change(&mut joined.invites);
        let next = next(current.id, current.generation + 1, &joined)?;
        self.write(&Record::of(&next), State::Kept, current.generation)?;
        self.place(&Record::of(&next));
        Ok((next, changed))
    }

    /// Keeps a note of `kind` under `id` until what it is about is done, so
    /// that a stop in between leaves the next start what to finish or undo.
    /// Written beside its place and renamed over it. A note is not sealed:
    /// what reads one acts only where the sealed records agree with it.
    pub(super) fn note(&self, kind: Note, id: &str, body: &[u8]) -> Result<(), RecordError> {
        if !is_id(id) {
            return Err(RecordError::Invalid("note"));
        }
        // Never more than is read back.
        if u64::try_from(body.len()).map_or(true, |len| len > MAX_NOTE_BYTES) {
            return Err(RecordError::Invalid("note"));
        }
        let _lock = self.lock(Lock::Write)?;
        let mut file = tempfile::Builder::new()
            .prefix(".note.")
            .suffix(".tmp")
            .tempfile_in(&self.directory)
            .map_err(io)?;
        file.write_all(body).map_err(io)?;
        file.persist(self.note_path(kind, id))
            .map_err(|error| io(error.error))?;
        sync_directory(&self.directory)
    }

    /// The notes of `kind`, by id. One that can't be read is left out.
    pub(super) fn notes(&self, kind: Note) -> Vec<(String, Vec<u8>)> {
        self.names_with(&[kind.extension()])
            .unwrap_or_default()
            .into_iter()
            .filter_map(|id| {
                let body = read_bounded(&self.note_path(kind, &id), MAX_NOTE_BYTES).ok()?;
                Some((id, body))
            })
            .collect()
    }

    /// Whether a record with the id `id` has a file, read or not. True where
    /// that can't be told.
    pub(super) fn has_record(&self, id: &str) -> bool {
        self.ids()
            .map_or(true, |ids| ids.iter().any(|kept| kept == id))
    }

    /// Whether a note of `kind` is kept under `id`.
    pub(super) fn noted(&self, kind: Note, id: &str) -> bool {
        is_id(id) && !absent(&self.note_path(kind, id)).unwrap_or(true)
    }

    /// Holds the work notes of `kind` note, by every key it is about (a
    /// founding's person and device keys), for as long as it runs: a note
    /// naming any of them, in any place, a copy included, is then held. None
    /// when one is held already, by this process or another, or can't be.
    pub(super) fn hold_note(&self, kind: Note, keys: &[PublicKey]) -> Option<NoteHold> {
        // Made where the records are, as their lock makes it.
        drop(self.lock(Lock::Write).ok()?);
        // Each held so far is let go, its file gone, when a later one can't be.
        let mut hold = NoteHold {
            held: Vec::with_capacity(keys.len()),
        };
        for key in keys {
            // A key's one spelling, lowercase hexadecimal: a file name.
            let path = self
                .directory
                .join(format!("{key}.{}.hold", kind.extension()));
            let mut options = std::fs::OpenOptions::new();
            options.read(true).write(true).create(true).truncate(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
            }
            let file = options.open(&path).ok()?;
            fs2::FileExt::try_lock_exclusive(&file).ok()?;
            hold.held.push((path, file));
        }
        Some(hold)
    }

    /// Whether this store keeps the keys a founding made while no record
    /// names either, as either of its keys: then they are that founding's
    /// alone. Not when a record can't be read to say.
    pub(super) fn holds_unnamed_keys(
        &self,
        class: &KeystoreClass,
        person: PublicKey,
        device: PublicKey,
    ) -> Result<bool, RecordError> {
        if Class::named(class) != Some(self.keystore.class()) {
            return Ok(false);
        }
        let _lock = self.lock(Lock::Read)?;
        for id in self.ids()? {
            // A join's keys are this device's too.
            let opened = self.read(&id)?;
            if names_either(opened.record.body.keys(), person, device) {
                return Ok(false);
            }
        }
        Ok(self.keystore.read(Item::Key(&person)).is_ok())
    }

    /// Drops the note of `kind` under `id`, once what it was about is done.
    pub(super) fn unnote(&self, kind: Note, id: &str) -> Result<(), RecordError> {
        if !is_id(id) {
            return Err(RecordError::Invalid("note"));
        }
        remove(&self.note_path(kind, id))?;
        sync_directory(&self.directory)
    }

    /// The keystore class this build keeps keys under.
    pub(super) fn class(&self) -> Class {
        self.keystore.class()
    }

    /// A new id for a note that names no record.
    pub(super) fn new_note_id() -> Result<String, RecordError> {
        new_id()
    }

    fn note_path(&self, kind: Note, id: &str) -> PathBuf {
        self.directory.join(format!("{id}.{}", kind.extension()))
    }

    /// Deletes the keys a founding made for a record it never kept, unless a
    /// record names one of them, or one can't be read to say: those keys
    /// then stay.
    pub(super) fn forget_unnamed_keys(
        &self,
        class: &KeystoreClass,
        person: PublicKey,
        device: PublicKey,
    ) -> Result<(), RecordError> {
        let _lock = self.lock(Lock::Write)?;
        for id in self.ids()? {
            // A join's keys are this device's too.
            let opened = self.read(&id)?;
            if names_either(opened.record.body.keys(), person, device) {
                return Err(RecordError::Exists);
            }
        }
        OrganizationKeys::open(&self.keystore, class, person, device)
            .map_err(|_| RecordError::OtherBuild)?
            .forget()
            .map_err(RecordError::Keystore)
    }

    /// New keys for an organization this device founds, kept in this
    /// store's keystore until a record names them or they are forgotten.
    pub(super) fn new_keys(&self) -> Result<OrganizationKeys, KeysError> {
        OrganizationKeys::generate(&self.keystore)
    }

    /// Forgets the record and deletes what is left of it, its keys first.
    /// Only a record whose seal holds is forgotten: trusted state that fails
    /// its check drops nothing. A record that is not there is `Missing`.
    pub fn forget(&self, kept: &Kept) -> Result<(), RecordError> {
        self.forget_with(kept, |_| {})
    }

    /// As [`Self::forget`], with `change` made to the record's progress in
    /// the same sealed write: what the reading that decided it had seen is
    /// kept together with the decision, before anything is dropped.
    pub fn forget_with(
        &self,
        kept: &Kept,
        change: impl FnOnce(&mut Progress),
    ) -> Result<(), RecordError> {
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        // In the state it is in now: a join this device runs is forgotten
        // as one, with what its reading saw, and a record that changed state
        // since is not.
        let Opened { mut record, state } = self.read(&kept.id)?;
        match (state, &mut record.body) {
            (State::Kept, Body::Joined(joined)) if !kept.joining => change(&mut joined.progress),
            (State::Joining, Body::Joining(joining)) if kept.joining => {
                change(&mut joining.progress);
            }
            (State::Forgotten, _) => return Err(RecordError::Missing),
            _ => return Err(RecordError::Changed),
        }
        let before = record.generation;
        let forgotten = Record {
            generation: before + 1,
            ..record
        };
        self.write(&forgotten, State::Forgotten, before)?;
        self.place(&forgotten);
        // Forgotten from here; if dropping what is left stops, the next
        // write does it.
        let _ = self.drop_forgotten(&forgotten);
        Ok(())
    }

    /// Stages `next` in `state` and makes the write happen, by deleting the
    /// seal of `before`. The seal was read a moment ago: if it is not there
    /// to delete now, something else took it, and the older file may still
    /// hold where it went.
    fn write(&self, next: &Record, state: State, before: u64) -> Result<(), RecordError> {
        if let Err(error) = self.stage(next, state) {
            self.unstage(next);
            return Err(error);
        }
        if let Err(error) = Seal::delete(&self.keystore, &next.id, before) {
            self.unstage(next);
            return Err(RecordError::Keystore(error));
        }
        crash_point("committed");
        Ok(())
    }

    /// Finishes, under the write lock, what a stopped drop or add left: the
    /// keys and files of forgotten records, and marked seals. The app does
    /// it once as it starts, so that no private key of a forgotten record
    /// waits in the keystore for some later write. Makes nothing where no
    /// record was ever kept.
    pub fn tidy_at_start(&self) -> Result<(), RecordError> {
        if absent(&self.directory)? {
            return Ok(());
        }
        let _lock = self.lock(Lock::Write)?;
        self.tidy();
        Ok(())
    }

    /// What every write does first, and nothing depends on: drops what is
    /// left of forgotten records, then sweeps the marked records that have
    /// no file, which a stopped add or drop leaves.
    fn tidy(&self) {
        for id in self.ids().unwrap_or_default() {
            if let Ok(Opened {
                record,
                state: State::Forgotten,
            }) = self.read(&id)
            {
                let _ = self.drop_forgotten(&record);
            }
        }
        for id in self.marked().unwrap_or_default() {
            let _ = self.sweep(&id);
        }
    }

    /// Marks a record whose seals may be swept once it has no file, with the
    /// generation to sweep where the store can't list them.
    fn mark(&self, files: &Files, generation: u64) -> Result<(), RecordError> {
        // Written beside it and renamed over it, which replaces whatever is
        // there without opening it: a pipe would wait for a reader.
        let mut file = tempfile::Builder::new()
            .prefix(".mark.")
            .suffix(".tmp")
            .tempfile_in(&self.directory)
            .map_err(io)?;
        file.write_all(generation.to_string().as_bytes())
            .map_err(io)?;
        file.persist(&files.mark).map_err(|error| io(error.error))?;
        sync_directory(&self.directory)
    }

    /// Deletes the files of a forgotten record, then its seal, marked so
    /// that a stop in between leaves nothing the next write does not sweep.
    fn drop_forgotten(&self, forgotten: &Record) -> Result<(), RecordError> {
        let files = self.files(&forgotten.id)?;
        // The keys first, while the forgotten record still says they go: a
        // drop that stops here is made again by the next write.
        for key in forgotten.body.keys() {
            self.keystore
                .remove(Item::Key(key))
                .map_err(RecordError::Keystore)?;
        }
        crash_point("keys dropped");
        self.mark(&files, forgotten.generation)?;
        held_files::drop_chains(&self.keystore, &self.directory, &files, &forgotten.id)?;
        remove(&files.next)?;
        remove(&files.current)?;
        let _ = sync_directory(&self.directory);
        crash_point("dropped");
        Seal::remove(&self.keystore, &forgotten.id, forgotten.generation)
            .map_err(RecordError::Keystore)?;
        remove(&files.mark)
    }

    /// Sweeps a marked record: one with no file loses its seals, every one
    /// the store lists, or else the one its mark names. One with a file
    /// keeps everything but the mark: a mark is no reason to drop a record.
    fn sweep(&self, id: &str) -> Result<(), RecordError> {
        let files = self.files(id)?;
        if absent(&files.current)? && absent(&files.next)? {
            let listed = self.keystore.seals().map_err(RecordError::Keystore)?;
            let mark = read_bounded(&files.mark, MAX_MARK_BYTES).ok();
            for generation in to_sweep(id, listed, mark.as_deref()) {
                Seal::remove(&self.keystore, id, generation).map_err(RecordError::Keystore)?;
            }
        }
        remove(&files.mark)?;
        let _ = sync_directory(&self.directory);
        Ok(())
    }

    /// The record `id` as it is kept: a forgotten one is not.
    fn open(&self, id: &str) -> Result<Kept, RecordError> {
        kept(Ok(self.read(id)?)).unwrap_or(Err(RecordError::Missing))
    }

    /// The record `id` as it is now. A staged generation that holds is the
    /// newest one: its write is finished before it is read, and until that
    /// succeeds the record is the error. A staged file that does not hold was
    /// undone, or is not this app's, and the record is its own file.
    fn read(&self, id: &str) -> Result<Opened, RecordError> {
        let files = self.files(id)?;
        match self.open_file(&files.next, id) {
            Ok(next) => self.finish(&next.record, &files).map(|()| next),
            Err(_) => self.open_file(&files.current, id),
        }
    }

    /// Reads one file and checks its seal before anything in it is used.
    fn open_file(&self, path: &Path, id: &str) -> Result<Opened, RecordError> {
        #[derive(Deserialize)]
        struct Version {
            version: u32,
        }
        let bytes = match read_bounded(path, MAX_RECORD_BYTES) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(RecordError::Missing);
            }
            Err(error) => return Err(io(error)),
        };
        let Version { version } = serde_json::from_slice(&bytes).map_err(unreadable)?;
        if !READABLE.contains(&version) {
            return Err(RecordError::Version(version));
        }
        let saved: Saved = serde_json::from_slice(&bytes).map_err(unreadable)?;
        if saved.id != id {
            return Err(RecordError::Misplaced);
        }
        let body: Body = serde_json::from_str(saved.joined.get()).map_err(unreadable)?;
        // Another build's seal is another build's item: reading it could
        // make the system ask whether this build may.
        if Class::named(body.class()) != Some(self.keystore.class()) {
            return Err(RecordError::OtherBuild);
        }
        let seal =
            Seal::read(&self.keystore, id, saved.generation).map_err(|error| match error {
                Unsealed::Broken => RecordError::Tampered,
                Unsealed::Keystore(error) => RecordError::Keystore(error),
            })?;
        let covered = Covered {
            version: saved.version,
            record: id,
            generation: saved.generation,
            state: saved.state.as_str(),
            body: saved.joined.get().as_bytes(),
        };
        if !seal.holds(covered, &saved.seal) {
            return Err(RecordError::Tampered);
        }
        body.check(&self.keystore)?;
        // A join is only ever kept as one, and an organization never as a join.
        let fits = matches!(
            (saved.state, &body),
            (State::Joining, Body::Joining(_))
                | (State::Kept, Body::Joined(_))
                | (State::Forgotten, _)
        );
        if !fits {
            return Err(RecordError::Invalid("state"));
        }
        Ok(Opened {
            record: Record {
                id: saved.id,
                generation: saved.generation,
                body,
            },
            state: saved.state,
        })
    }

    /// Writes `kept` in `state` beside its record, sealed with a new item of
    /// its generation. The caller takes it back if this fails.
    fn stage(&self, kept: &Record, state: State) -> Result<(), RecordError> {
        let seal =
            Seal::add(&self.keystore, &kept.id, kept.generation).map_err(RecordError::Keystore)?;
        crash_point("sealed");
        let body = serde_json::to_string(&kept.body).map_err(io)?;
        let covered = Covered {
            version: VERSION,
            record: &kept.id,
            generation: kept.generation,
            state: state.as_str(),
            body: body.as_bytes(),
        };
        let saved = Saved {
            version: VERSION,
            id: kept.id.clone(),
            generation: kept.generation,
            state,
            seal: seal.tag(covered),
            joined: RawValue::from_string(body).map_err(io)?,
        };
        let mut bytes = serde_json::to_vec_pretty(&saved).map_err(io)?;
        bytes.push(b'\n');
        // Never written larger than it may be read.
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(RecordError::Invalid("size"));
        }
        // On Unix, created readable by this account only.
        let mut file = tempfile::Builder::new()
            .prefix(".joined.")
            .suffix(".tmp")
            .tempfile_in(&self.directory)
            .map_err(io)?;
        file.write_all(&bytes)
            .and_then(|()| file.as_file().sync_all())
            .map_err(io)?;
        // Only a staged file that does not hold is ever here to replace: a
        // write reads the record, which finishes one that does, first.
        file.persist(self.files(&kept.id)?.next)
            .map_err(|error| io(error.error))?;
        sync_directory(&self.directory)?;
        crash_point("staged");
        Ok(())
    }

    /// Takes back a staged write that did not happen: its file, then its
    /// item. An item that stays is replaced by the record's next write, or,
    /// for an add, swept by the write after.
    fn unstage(&self, kept: &Record) {
        if let Ok(files) = self.files(&kept.id) {
            let _ = remove(&files.next);
        }
        let _ = Seal::remove(&self.keystore, &kept.id, kept.generation);
    }

    /// The staged file takes the record's place. The write has happened, so
    /// if this fails the next read does it.
    fn place(&self, kept: &Record) {
        if let Ok(files) = self.files(&kept.id) {
            if std::fs::rename(&files.next, &files.current).is_ok() {
                crash_point("placed");
                let _ = sync_directory(&self.directory);
            }
        }
    }

    /// Finishes the write of a staged generation that holds. Until the item
    /// before it is gone the older file holds too, and until the staged file
    /// has taken its place a later write could not stage beside it.
    fn finish(&self, next: &Record, files: &Files) -> Result<(), RecordError> {
        if next.generation > 1 {
            Seal::remove(&self.keystore, &next.id, next.generation - 1)
                .map_err(RecordError::Keystore)?;
        }
        crash_point("finished");
        match std::fs::rename(&files.next, &files.current) {
            Ok(()) => {
                let _ = sync_directory(&self.directory);
                Ok(())
            }
            // Another reader finished it first.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io(error)),
        }
    }

    /// Whether a record names `organization` that is not a join that ended.
    /// An ended join keeps its link from being run again (D0 5.2), never the
    /// workspace from being joined with another invite. A record that can't
    /// be read holds it.
    fn holds_beside_ended_joins(&self, organization: &OrgId) -> Result<bool, RecordError> {
        for id in self.ids()? {
            if !self.names(&id, organization)? {
                continue;
            }
            let ended = matches!(
                self.read(&id),
                Ok(Opened {
                    record: Record {
                        body: Body::Joining(ref joining),
                        ..
                    },
                    state: State::Joining,
                }) if matches!(joining.stage, Stage::Ended { .. })
            );
            if !ended {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn holds(&self, organization: &OrgId) -> Result<bool, RecordError> {
        for id in self.ids()? {
            if self.names(&id, organization)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether either file of `id` names `organization`, whatever else is in
    /// it and whether or not its seal holds.
    fn names(&self, id: &str, organization: &OrgId) -> Result<bool, RecordError> {
        #[derive(Deserialize)]
        struct Peek {
            joined: Named,
        }
        #[derive(Deserialize)]
        struct Named {
            organization: String,
        }
        let files = self.files(id)?;
        Ok([files.current, files.next].iter().any(|path| {
            read_bounded(path, MAX_RECORD_BYTES)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Peek>(&bytes).ok())
                .is_some_and(|peek| {
                    peek.joined.organization.as_bytes() == organization.as_str().as_bytes()
                })
        }))
    }

    /// The names of the records in this home, each once, in order: those
    /// with a record file or a staged one.
    fn ids(&self) -> Result<Vec<String>, RecordError> {
        self.names_with(&["json", "next"])
    }

    /// The records marked to be swept once they have no file.
    fn marked(&self) -> Result<Vec<String>, RecordError> {
        self.names_with(&["sweep"])
    }

    /// The record names that have a file with one of `extensions`.
    fn names_with(&self, extensions: &[&str]) -> Result<Vec<String>, RecordError> {
        let entries = match std::fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io(error)),
        };
        let mut ids = std::collections::BTreeSet::new();
        for entry in entries {
            let path = PathBuf::from(entry.map_err(io)?.file_name());
            let id = path.file_stem().and_then(|stem| stem.to_str());
            let extension = path.extension().and_then(|extension| extension.to_str());
            if let (Some(id), Some(extension)) = (id, extension) {
                if is_id(id) && extensions.contains(&extension) {
                    ids.insert(id.to_string());
                }
            }
        }
        Ok(ids.into_iter().collect())
    }

    fn files(&self, id: &str) -> Result<Files, RecordError> {
        if !is_id(id) {
            return Err(RecordError::Misplaced);
        }
        let file = |extension| self.directory.join(format!("{id}.{extension}"));
        Ok(Files {
            current: file("json"),
            next: file("next"),
            mark: file("sweep"),
            held: file("held"),
            journal: file("journal"),
            pending: file("pending"),
            pending_journal: file("pending-journal"),
            log: file("log"),
            log_journal: file("log-journal"),
        })
    }

    /// Holds the directory's lock until dropped: shared to read, exclusive
    /// to write. A home with no records has nothing to read and gives no
    /// lock.
    fn lock(&self, lock: Lock) -> Result<Option<std::fs::File>, RecordError> {
        if matches!(lock, Lock::Read) && absent(&self.directory)? {
            return Ok(None);
        }
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.directory).map_err(io)?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Not through a link, and not waiting on what another program
            // put there in its place.
            options
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = options.open(self.directory.join(".lock")).map_err(io)?;
        if !file.metadata().map_err(io)?.is_file() {
            return Err(io("the lock is not a regular file"));
        }
        match lock {
            Lock::Read => fs2::FileExt::lock_shared(&file),
            Lock::Write => fs2::FileExt::lock_exclusive(&file),
        }
        .map_err(io)?;
        Ok(Some(file))
    }
}

/// A record as `list` gives it: one that is forgotten is not given at all.
/// An organization this device belongs to, as `opened` is: a join it runs,
/// and a forgotten record, are none.
fn kept(opened: Result<Opened, RecordError>) -> Option<Result<Kept, RecordError>> {
    match opened {
        Ok(Opened {
            record:
                Record {
                    id,
                    generation,
                    body: Body::Joined(joined),
                },
            state: State::Kept,
        }) => Some(Ok((*joined).kept(id, generation))),
        Ok(_) => None,
        Err(error) => Some(Err(error)),
    }
}

/// A join this device runs, as `opened` is.
fn joining(opened: Opened) -> Option<JoiningRecord> {
    match opened {
        Opened {
            record:
                Record {
                    id,
                    generation,
                    body: Body::Joining(joining),
                },
            state: State::Joining,
        } => Some(JoiningRecord {
            id,
            generation,
            joining: *joining,
        }),
        _ => None,
    }
}

/// `joined` as generation `generation` of record `id`, as it reads back: a
/// hello still waiting is kept as one that went unanswered, since it never
/// will be once the app has quit.
fn next(id: String, generation: u64, joined: &Joined) -> Result<Kept, RecordError> {
    let body = serde_json::to_vec(joined).map_err(io)?;
    let joined: Joined = serde_json::from_slice(&body).map_err(io)?;
    Ok(joined.kept(id, generation))
}

/// The generations to sweep of a record with no file: every one the store
/// lists, or else the one its mark names.
fn to_sweep(id: &str, listed: Option<Vec<(String, u64)>>, mark: Option<&[u8]>) -> Vec<u64> {
    match listed {
        Some(seals) => seals
            .into_iter()
            .filter(|(record, _)| record == id)
            .map(|(_, generation)| generation)
            .collect(),
        None => mark
            .and_then(|mark| std::str::from_utf8(mark).ok())
            .and_then(|text| text.trim().parse().ok())
            .into_iter()
            .collect(),
    }
}

/// Whether nothing is at `path`. Any doubt is not nothing.
fn absent(path: &Path) -> Result<bool, RecordError> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(io(error)),
    }
}

/// Reads at most `limit` bytes of a regular file of this app's: not a link,
/// and not a pipe or device another program put there to stall a read under
/// the lock, which the open does not wait on either.
fn read_bounded(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK,
    );
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    if metadata.len() > limit {
        return Err(std::io::Error::other("larger than a record can be"));
    }
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Deletes a file. One that is already gone is deleted.
fn remove(path: &Path) -> Result<(), RecordError> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(io(error)),
        _ => Ok(()),
    }
}

/// Where a test stops a write as a crash would: nothing after it runs, and
/// nothing is undone. It does nothing outside tests.
fn crash_point(point: &'static str) {
    #[cfg(test)]
    tests::crash_at(point);
    #[cfg(not(test))]
    let _ = point;
}

/// A new name for a record: 16 random bytes in lowercase hex.
fn new_id() -> Result<String, RecordError> {
    let mut bytes = [0_u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| io("the system's random generator failed"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Whether a record's `keys` name `person` or `device`, each as either of
/// its keys: a note that swaps a record's keys still names them.
fn names_either(keys: [&PublicKey; 2], person: PublicKey, device: PublicKey) -> bool {
    keys.into_iter()
        .any(|named| *named == person || *named == device)
}

fn is_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Makes a rename or a removal in `directory` survive a crash.
fn sync_directory(directory: &Path) -> Result<(), RecordError> {
    #[cfg(unix)]
    std::fs::File::open(directory)
        .and_then(|directory| directory.sync_all())
        .map_err(io)?;
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

#[cfg(test)]
pub(super) mod tests {
    use std::ffi::OsStr;

    use dure_team::identity::Use;

    use super::super::keys::test_key as key;
    use super::super::keystore::{test_file_store, Build, Item};
    use super::*;

    fn joined(organization: &str) -> Joined {
        Joined {
            organization: OrgId::new(organization).unwrap(),
            name: "Harbor".into(),
            host: Host {
                relay_endpoint: "relay.example:443".into(),
                server_id: "server-1".into(),
                fingerprint: format!("SHA256:{}", "A".repeat(43)),
            },
            root_key: key(1),
            principal: PrincipalId::new("prn-theo").unwrap(),
            device: DeviceId::new("mdev-theo1").unwrap(),
            person_key: key(2),
            device_key: key(3),
            keystore_class: Class::File.name(),
            invites: Invites::default(),
            progress: Progress::default(),
        }
    }

    /// A QA root with its file store, and the records of that home.
    fn home() -> (tempfile::TempDir, Organizations) {
        let (temporary, keystore) = test_file_store();
        let organizations = Organizations::new(temporary.path(), keystore);
        (temporary, organizations)
    }

    fn file(organizations: &Organizations, kept: &Kept) -> PathBuf {
        organizations.files(kept.id()).unwrap().current
    }

    fn staged(organizations: &Organizations, kept: &Kept) -> PathBuf {
        organizations.files(kept.id()).unwrap().next
    }

    fn only(organizations: &Organizations) -> Result<Kept, RecordError> {
        let mut listed = organizations.list().unwrap();
        assert_eq!(listed.len(), 1);
        listed.remove(0)
    }

    fn holds(organizations: &Organizations, kept: &Kept, generation: u64) -> bool {
        Seal::read(&organizations.keystore, kept.id(), generation).is_ok()
    }

    fn at(noticed: u64) -> Progress {
        Progress {
            noticed,
            ..Progress::default()
        }
    }

    /// Moves the record's count of uses noticed to `noticed`.
    fn advance(
        organizations: &Organizations,
        kept: &Kept,
        noticed: u64,
    ) -> Result<Kept, RecordError> {
        organizations
            .update_progress(kept, |progress| progress.noticed = noticed)
            .map(|(kept, ())| kept)
    }

    type Hook = (&'static str, Box<dyn FnOnce()>);

    thread_local! {
        static HOOK: std::cell::RefCell<Option<Hook>> = const { std::cell::RefCell::new(None) };
    }

    /// Runs the hook set for `point`, once.
    pub(super) fn crash_at(point: &'static str) {
        let hook =
            HOOK.with_borrow_mut(|hook| hook.take_if(|(at, _)| *at == point).map(|(_, run)| run));
        if let Some(run) = hook {
            run();
        }
    }

    /// Runs `run` with `hook` run when it reaches `point`.
    fn hooked(point: &'static str, hook: impl FnOnce() + 'static, run: impl FnOnce()) {
        HOOK.set(Some((point, Box::new(hook))));
        run();
        HOOK.set(None);
    }

    /// Runs `run` as if the app stopped at `point`; says whether it got
    /// there.
    pub(in crate::team) fn stopping_at(point: &'static str, run: impl FnOnce()) -> bool {
        HOOK.set(Some((point, Box::new(|| panic!("the app stopped here")))));
        let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err();
        HOOK.set(None);
        stopped
    }

    /// Changes one field of the file's record, as another program could.
    fn change(path: &Path, field: &str, value: serde_json::Value) {
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        saved["joined"][field] = value;
        std::fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
    }

    /// The next generation staged and not yet written, as a write stopped
    /// before the item of the generation before was deleted.
    fn stopped_before_the_write(organizations: &Organizations, kept: &Kept, noticed: u64) -> Kept {
        let joined = Joined {
            progress: at(noticed),
            ..kept.joined.clone()
        };
        let next = next(kept.id.clone(), kept.generation + 1, &joined).unwrap();
        organizations
            .stage(&Record::of(&next), State::Kept)
            .unwrap();
        next
    }

    #[test]
    fn a_record_is_added_once_and_read_back_whole() {
        let (_temporary, organizations) = home();
        let harbor = joined("org-harbor");
        assert_eq!(organizations.find(&harbor.organization), Ok(None));
        let kept = organizations.add(harbor.clone()).unwrap();
        assert_eq!(kept.joined(), &harbor);
        assert_eq!(only(&organizations), Ok(kept.clone()));
        assert_eq!(
            organizations.find(&harbor.organization),
            Ok(Some(kept.clone()))
        );

        // The same organization again, with other keys, replaces nothing.
        let again = Joined {
            device_key: key(9),
            ..joined("org-harbor")
        };
        assert_eq!(organizations.add(again), Err(RecordError::Exists));
        assert_eq!(only(&organizations), Ok(kept));
    }

    #[test]
    fn a_record_that_fails_its_check_still_holds_its_organization() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        change(
            &file(&organizations, &kept),
            "rootKey",
            serde_json::json!(key(9).to_string()),
        );
        assert_eq!(only(&organizations), Err(RecordError::Tampered));
        assert_eq!(
            organizations.add(joined("org-harbor")),
            Err(RecordError::Exists)
        );
    }

    #[test]
    fn a_record_is_filed_under_a_name_the_app_made() {
        let (_temporary, organizations) = home();
        let first = organizations.add(joined("org-harbor")).unwrap();
        let second = organizations.add(joined("ORG-HARBOR")).unwrap();
        for kept in [&first, &second] {
            assert!(is_id(kept.id()));
            let name = file(&organizations, kept);
            assert_eq!(name.file_stem(), Some(OsStr::new(kept.id())));
            assert!(!name.to_string_lossy().to_lowercase().contains("harbor"));
        }
        assert_ne!(first.id(), second.id());
        assert_eq!(organizations.list().unwrap().len(), 2);
    }

    #[test]
    fn progress_moves_the_generation_and_the_pins_stay() {
        let (_temporary, organizations) = home();
        let harbor = joined("org-harbor");
        let kept = organizations.add(harbor.clone()).unwrap();

        let mut uses = KeyUses::default();
        let hello = uses.send();
        assert_eq!(uses.opened(hello, 1), Use::Own);
        let _waiting = uses.send();
        let (next, ()) = organizations
            .update_progress(&kept, |progress| {
                *progress = Progress {
                    noticed: 42,
                    uses,
                    ..Progress::default()
                }
            })
            .unwrap();
        assert_eq!(next.generation, 2);
        assert_eq!(next.joined().progress.noticed, 42);
        assert_eq!(
            Joined {
                progress: harbor.progress.clone(),
                ..next.joined().clone()
            },
            harbor
        );
        assert_eq!(only(&organizations), Ok(next.clone()));
        assert!(!holds(&organizations, &kept, 1));
        assert!(!staged(&organizations, &kept).exists());

        // A hello that was under way when the app quit still explains a use.
        let mut uses = only(&organizations).unwrap().joined().progress.uses;
        let hello = uses.send();
        assert_eq!(uses.opened(hello, 3), Use::Own);
    }

    #[test]
    fn an_older_copy_put_back_fails_its_check() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        let older = std::fs::read(&path).unwrap();
        let next = advance(&organizations, &kept, 7).unwrap();
        let newer = std::fs::read(&path).unwrap();
        std::fs::write(&path, &older).unwrap();
        assert_eq!(only(&organizations), Err(RecordError::Tampered));
        assert_eq!(
            organizations.find(&kept.joined().organization),
            Err(RecordError::Tampered)
        );
        // Nor as a staged file beside the record.
        std::fs::write(&path, &newer).unwrap();
        std::fs::write(staged(&organizations, &kept), &older).unwrap();
        assert_eq!(only(&organizations), Ok(next));
    }

    #[test]
    fn a_write_stopped_before_it_happened_is_finished_or_never_was() {
        // Staged, and the item before not yet deleted: both files hold.
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let next = stopped_before_the_write(&organizations, &kept, 5);
        assert_eq!(only(&organizations), Ok(next.clone()));
        assert!(!holds(&organizations, &kept, 1));
        assert!(!staged(&organizations, &kept).exists());
        // Now the older file is an older copy.
        assert_eq!(advance(&organizations, &next, 6).unwrap().generation, 3);

        // The staged file taken away before reading: the write never was.
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        stopped_before_the_write(&organizations, &kept, 5);
        std::fs::remove_file(staged(&organizations, &kept)).unwrap();
        assert_eq!(only(&organizations), Ok(kept));
    }

    #[test]
    fn a_write_that_happened_and_stopped_is_finished_by_reading() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let next = stopped_before_the_write(&organizations, &kept, 5);
        Seal::remove(&organizations.keystore, kept.id(), 1).unwrap();
        assert_eq!(only(&organizations), Ok(next.clone()));
        assert!(!staged(&organizations, &kept).exists());

        // Taking the staged file away then leaves nothing that holds.
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        stopped_before_the_write(&organizations, &kept, 5);
        Seal::remove(&organizations.keystore, kept.id(), 1).unwrap();
        std::fs::remove_file(staged(&organizations, &kept)).unwrap();
        assert_eq!(only(&organizations), Err(RecordError::Tampered));
    }

    #[test]
    fn a_write_cut_short_before_staging_is_made_again() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        // The next generation's item is there, and no file has it.
        Seal::add(&organizations.keystore, kept.id(), 2).unwrap();
        assert_eq!(only(&organizations), Ok(kept.clone()));
        let next = advance(&organizations, &kept, 3).unwrap();
        assert_eq!(only(&organizations), Ok(next));
    }

    #[test]
    fn writes_from_two_places_at_once_keep_one_record() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        std::thread::scope(|scope| {
            for writer in 0..2_u64 {
                let (organizations, kept) = (organizations.clone(), kept.clone());
                scope.spawn(move || {
                    for _ in 0..10 {
                        organizations
                            .update_progress(&kept, |progress| progress.noticed += 1 + writer)
                            .unwrap();
                        organizations.list().unwrap().remove(0).unwrap();
                    }
                });
            }
        });
        let last = only(&organizations).unwrap();
        assert_eq!(last.generation, 21);
        // No change was lost in another.
        assert_eq!(last.joined().progress.noticed, 10 + 20);
        for generation in 1..21 {
            assert!(!holds(&organizations, &kept, generation), "{generation}");
        }
    }

    #[test]
    fn a_changed_record_fails_its_check() {
        for (field, value) in [
            ("rootKey", serde_json::json!(key(9).to_string())),
            ("deviceKey", serde_json::json!(key(9).to_string())),
            ("principal", serde_json::json!("prn-mallory")),
            (
                "host",
                serde_json::json!({
                    "relayEndpoint": "relay.other:443",
                    "serverId": "server-1",
                    "fingerprint": format!("SHA256:{}", "A".repeat(43)),
                }),
            ),
            (
                "progress",
                serde_json::json!({ "uses": { "counted": 9, "unanswered": 0 }, "noticed": 0, "told": 0 }),
            ),
        ] {
            let (_temporary, organizations) = home();
            let kept = organizations.add(joined("org-harbor")).unwrap();
            change(&file(&organizations, &kept), field, value);
            assert_eq!(only(&organizations), Err(RecordError::Tampered), "{field}");
        }

        // The seal covers the bytes as kept: the same record spelled
        // another way is not the record that was sealed.
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            text.replacen("\"organization\":", "\"organization\" :", 1),
        )
        .unwrap();
        assert_eq!(only(&organizations), Err(RecordError::Tampered));
    }

    #[test]
    fn a_key_under_which_anyone_can_sign_does_not_load() {
        // The order-1 key, and the same point spelled with y = p + 1.
        for weak in [
            format!("01{}", "00".repeat(31)),
            format!("ee{}7f", "ff".repeat(30)),
        ] {
            for field in ["rootKey", "personKey", "deviceKey"] {
                let (_temporary, organizations) = home();
                let kept = organizations.add(joined("org-harbor")).unwrap();
                change(&file(&organizations, &kept), field, serde_json::json!(weak));
                let error = only(&organizations).unwrap_err();
                assert!(
                    matches!(error, RecordError::Unreadable(_)),
                    "{field}: {error:?}"
                );
            }
        }
    }

    #[test]
    fn a_deleted_or_replaced_seal_fails_its_check() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let item = Item::Seal {
            record: kept.id(),
            generation: 1,
        };
        organizations.keystore.remove(item).unwrap();
        assert_eq!(only(&organizations), Err(RecordError::Tampered));

        // Another key under the seal's name, as another program could put
        // there on a class that does not bind items to the app.
        let mut content = [5_u8; 40];
        content[32..].copy_from_slice(&1_u64.to_be_bytes());
        organizations.keystore.add(item, &content).unwrap();
        assert_eq!(only(&organizations), Err(RecordError::Tampered));
    }

    #[test]
    fn a_record_that_fails_its_check_opens_no_keys_and_is_not_forgotten() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        change(&path, "rootKey", serde_json::json!(key(9).to_string()));
        // `keys` takes a `Kept`, and no checked record is to be had.
        assert_eq!(only(&organizations), Err(RecordError::Tampered));
        assert_eq!(organizations.forget(&kept), Err(RecordError::Tampered));
        assert!(path.exists());
        assert!(holds(&organizations, &kept, 1));
    }

    #[test]
    fn a_record_of_another_build_is_not_read() {
        let (temporary, organizations) = home();
        organizations.add(joined("org-harbor")).unwrap();
        // The same home, opened by a build without the file store. Its
        // system store is not touched: on a machine without one, reading
        // would fail as `Keystore(Unavailable)`.
        let system = Keystore::choose(
            temporary.path(),
            None,
            None,
            Build {
                debug: true,
                system: Class::OsUnbound,
                entitled: false,
                bound_keychain: None,
            },
        )
        .unwrap();
        let other = Organizations::new(temporary.path(), system);
        assert_eq!(only(&other), Err(RecordError::OtherBuild));
    }

    #[test]
    fn a_forgotten_record_and_its_seals_are_gone() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let next = advance(&organizations, &kept, 1).unwrap();
        // A write cut short left the generation after it.
        Seal::add(&organizations.keystore, kept.id(), 3).unwrap();
        // A stale `Kept` forgets the record as it is now.
        organizations.forget(&kept).unwrap();
        assert_eq!(organizations.forget(&kept), Err(RecordError::Missing));
        assert_eq!(organizations.list(), Ok(Vec::new()));
        assert!(std::fs::read_dir(&organizations.directory)
            .unwrap()
            .all(|entry| entry.unwrap().file_name() == ".lock"));
        for generation in 1..=3 {
            assert!(!holds(&organizations, &kept, generation), "{generation}");
        }
        assert_eq!(advance(&organizations, &next, 2), Err(RecordError::Missing));
        // The organization can be added again.
        organizations.add(joined("org-harbor")).unwrap();
    }

    #[test]
    fn a_forget_seals_its_change_and_a_drop_cut_short_takes_the_keys_as_the_app_starts() {
        let (_temporary, organizations) = home();
        let keys = super::super::keys::OrganizationKeys::generate(&organizations.keystore).unwrap();
        let kept = organizations
            .add(Joined {
                person_key: *keys.person(),
                device_key: *keys.device(),
                ..joined("org-harbor")
            })
            .unwrap();
        let staged = staged(&organizations, &kept);

        // The app stops once the forgetting is written, before anything is
        // dropped.
        assert!(stopping_at("committed", || {
            let _ = organizations.forget_with(&kept, |progress| progress.noticed = 7);
        }));
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&staged).unwrap()).unwrap();
        assert_eq!(written["state"], "forgotten");
        assert_eq!(written["joined"]["progress"]["noticed"], 7);
        assert!(organizations
            .keystore
            .read(Item::Key(keys.person()))
            .is_ok());

        // The app starts again: what is left goes, the keys first, with no
        // other write.
        organizations.tidy_at_start().unwrap();
        for key in [keys.person(), keys.device()] {
            assert_eq!(
                organizations.keystore.read(Item::Key(key)).err(),
                Some(KeystoreError::Missing)
            );
        }
        assert!(organizations
            .find(&OrgId::new("org-harbor").unwrap())
            .unwrap()
            .is_none());
    }

    #[test]
    fn tidying_at_start_makes_nothing_where_no_record_was_kept() {
        let (_temporary, organizations) = home();
        organizations.tidy_at_start().unwrap();
        assert!(!organizations.directory().exists());
    }

    #[test]
    fn a_record_that_is_not_there_is_not_forgotten() {
        let (temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let kept = advance(&organizations, &kept, 1).unwrap();
        let away = temporary.path().join("away.json");
        std::fs::rename(file(&organizations, &kept), &away).unwrap();
        assert_eq!(organizations.forget(&kept), Err(RecordError::Missing));
        // Nothing was deleted, so the record put back still holds, and is
        // forgotten when it is there.
        assert!(holds(&organizations, &kept, 2));
        std::fs::rename(&away, file(&organizations, &kept)).unwrap();
        assert_eq!(only(&organizations), Ok(kept.clone()));
        organizations.forget(&kept).unwrap();
        assert_eq!(organizations.list(), Ok(Vec::new()));
    }

    #[test]
    fn a_write_stopped_at_any_step_never_lets_an_older_copy_hold() {
        for point in ["sealed", "staged", "committed", "placed"] {
            let (_temporary, organizations) = home();
            let kept = organizations.add(joined("org-harbor")).unwrap();
            let older = std::fs::read(file(&organizations, &kept)).unwrap();
            assert!(stopping_at(point, || {
                let _ = advance(&organizations, &kept, 9);
            }));
            let now = only(&organizations).unwrap();
            assert!(!staged(&organizations, &kept).exists(), "{point}");
            if now.generation == 2 {
                // The write happened: the older copy, put back, does not.
                assert_eq!(now.joined().progress.noticed, 9, "{point}");
                std::fs::write(file(&organizations, &kept), &older).unwrap();
                assert_eq!(only(&organizations), Err(RecordError::Tampered), "{point}");
            } else {
                // It never did: the record is as it was, and writes go on.
                assert_eq!(now, kept, "{point}");
                assert_eq!(advance(&organizations, &now, 9).unwrap().generation, 2);
            }
        }
    }

    /// The records that have a seal in this home's keystore.
    fn sealed(organizations: &Organizations) -> Vec<String> {
        let seals = organizations.keystore.seals().unwrap().unwrap();
        let mut records: Vec<_> = seals.into_iter().map(|(record, _)| record).collect();
        records.dedup();
        records
    }

    fn no_seals(organizations: &Organizations, id: &str) -> bool {
        !sealed(organizations).iter().any(|record| record == id)
    }

    #[test]
    fn an_add_stopped_at_any_step_leaves_one_record_or_none() {
        for (point, holds) in [
            ("marked", false),
            ("sealed", false),
            ("staged", true),
            ("added", true),
            ("placed", true),
        ] {
            let (_temporary, organizations) = home();
            assert!(stopping_at(point, || {
                let _ = organizations.add(joined("org-harbor"));
            }));
            let left = organizations.marked().unwrap();
            assert_eq!(
                left.len(),
                usize::from(point != "added" && point != "placed")
            );
            // Joining again: a record that holds is kept, and the seal of
            // one that never had a file is swept away.
            let again = organizations.add(joined("org-harbor"));
            if holds {
                assert_eq!(again, Err(RecordError::Exists), "{point}");
            } else {
                assert!(again.is_ok(), "{point}");
                assert!(no_seals(&organizations, &left[0]), "{point}");
            }
            assert!(organizations.marked().unwrap().is_empty(), "{point}");
            assert!(only(&organizations).is_ok(), "{point}");
        }
    }

    #[test]
    fn a_record_with_a_file_keeps_its_seals() {
        let (_temporary, organizations) = home();
        let live = organizations.add(joined("org-live")).unwrap();
        let broken = organizations.add(joined("org-broken")).unwrap();
        change(
            &file(&organizations, &broken),
            "rootKey",
            serde_json::json!(key(9).to_string()),
        );
        // A staged file alone is a file too.
        let staged_only = organizations.add(joined("org-staged")).unwrap();
        std::fs::rename(
            file(&organizations, &staged_only),
            staged(&organizations, &staged_only),
        )
        .unwrap();
        // Marks another program made: a record with a file keeps its seals.
        for kept in [&live, &broken, &staged_only] {
            let files = organizations.files(kept.id()).unwrap();
            std::fs::write(files.mark, b"1").unwrap();
        }
        organizations.add(joined("org-other")).unwrap();
        assert!(organizations.marked().unwrap().is_empty());
        assert_eq!(
            organizations.find(&live.joined().organization),
            Ok(Some(live.clone()))
        );
        assert_eq!(
            organizations.find(&broken.joined().organization),
            Err(RecordError::Tampered)
        );
        for kept in [&live, &broken] {
            assert!(holds(&organizations, kept, 1));
        }
        assert_eq!(
            organizations.find(&staged_only.joined().organization),
            Ok(Some(staged_only))
        );
    }

    /// The QA store's file of each seal of record `id`.
    fn seal_files(temporary: &tempfile::TempDir, id: &str) -> Vec<PathBuf> {
        let directory = temporary.path().join("qa/.dure/team/qa-keys");
        let suffix = format!(".seal.{id}.");
        std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.to_string_lossy().contains(&suffix))
            .collect()
    }

    #[test]
    fn a_marked_record_with_a_staged_file_that_does_not_hold_keeps_its_seals() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let files = organizations.files(kept.id()).unwrap();
        std::fs::rename(&files.current, &files.next).unwrap();
        change(
            &files.next,
            "rootKey",
            serde_json::json!(key(9).to_string()),
        );
        std::fs::write(&files.mark, b"1").unwrap();
        organizations.add(joined("org-other")).unwrap();
        assert!(holds(&organizations, &kept, 1));
        assert!(!files.mark.exists());
    }

    #[test]
    fn what_to_sweep_is_what_the_store_lists_or_else_what_the_mark_names() {
        let listed = vec![
            ("a".to_string(), 1),
            ("b".to_string(), 2),
            ("a".to_string(), 3),
        ];
        assert_eq!(to_sweep("a", Some(listed), Some(b"9")), vec![1, 3]);
        assert_eq!(
            to_sweep("a", Some(Vec::new()), Some(b"9")),
            Vec::<u64>::new()
        );
        assert_eq!(to_sweep("a", None, Some(b"7\n")), vec![7]);
        assert_eq!(to_sweep("a", None, Some(b"seven")), Vec::<u64>::new());
        assert_eq!(to_sweep("a", None, None), Vec::<u64>::new());
    }

    #[test]
    fn a_sweep_that_fails_blocks_no_write() {
        let (temporary, organizations) = home();
        assert!(stopping_at("sealed", || {
            let _ = organizations.add(joined("org-stopped"));
        }));
        let stopped = organizations.marked().unwrap().remove(0);
        // Its seal can't be deleted now.
        for seal in seal_files(&temporary, &stopped) {
            std::fs::remove_file(&seal).unwrap();
            std::fs::create_dir_all(seal.join("in-the-way")).unwrap();
        }
        organizations.add(joined("org-other")).unwrap();
        // Tried again by the next write, once it can be.
        assert_eq!(organizations.marked().unwrap(), vec![stopped.clone()]);
        for seal in seal_files(&temporary, &stopped) {
            std::fs::remove_dir_all(&seal).unwrap();
        }
        organizations.add(joined("org-third")).unwrap();
        assert!(organizations.marked().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_or_an_endless_file_in_place_of_a_record_stalls_nothing() {
        let (_temporary, organizations) = home();
        let live = organizations.add(joined("org-live")).unwrap();
        let pipe = organizations
            .directory
            .join(format!("{}.json", "a".repeat(32)));
        let path = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: a valid C string and an ordinary mode.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let huge = organizations
            .directory
            .join(format!("{}.json", "c".repeat(32)));
        std::fs::File::create(&huge)
            .unwrap()
            .set_len(MAX_RECORD_BYTES + 1)
            .unwrap();

        let (done, finished) = std::sync::mpsc::channel();
        let worker = organizations.clone();
        std::thread::spawn(move || {
            let added = worker.add(joined("org-other")).is_ok();
            let listed = worker.list().unwrap();
            let _ = done.send((added, listed));
        });
        let (added, listed) = finished
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("nothing waits on a pipe or reads an endless file");
        assert!(added);
        assert!(listed.contains(&Ok(live)));
        assert_eq!(listed.iter().filter(|record| record.is_err()).count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_bounded_read_takes_only_a_regular_file_of_its_size() {
        let temporary = tempfile::tempdir().unwrap();
        let at = |name: &str| temporary.path().join(name);
        std::fs::write(at("file"), b"12345").unwrap();
        assert_eq!(read_bounded(&at("file"), 5).unwrap(), b"12345");
        assert!(read_bounded(&at("file"), 4).is_err());
        std::os::unix::fs::symlink(at("file"), at("link")).unwrap();
        assert!(read_bounded(&at("link"), 5).is_err());
        let pipe = std::ffi::CString::new(at("pipe").to_str().unwrap()).unwrap();
        // SAFETY: a valid C string and an ordinary mode.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        // A pipe with no writer opens at once and reads nothing; it is
        // still no record.
        assert!(read_bounded(&at("pipe"), 5).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_or_a_link_in_place_of_a_mark_or_the_lock_stalls_nothing() {
        let (temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        // A forget stopped once decided: the next write marks the record
        // before dropping it, where another program put a pipe.
        assert!(stopping_at("placed", || {
            let _ = organizations.forget(&kept);
        }));
        let fifo = |path: &Path| {
            let path = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
            // SAFETY: a valid C string and an ordinary mode.
            assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        };
        fifo(&organizations.files(kept.id()).unwrap().mark);

        let (done, finished) = std::sync::mpsc::channel();
        let worker = organizations.clone();
        std::thread::spawn(move || {
            let _ = done.send(worker.add(joined("org-other")).is_ok());
        });
        let added = finished
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("nothing waits on a pipe in place of a mark");
        assert!(added);
        assert!(no_seals(&organizations, kept.id()));

        // The lock replaced by a pipe or by a link: refused, at once.
        let lock = organizations.directory.join(".lock");
        std::fs::remove_file(&lock).unwrap();
        fifo(&lock);
        assert!(matches!(organizations.list(), Err(RecordError::Io(_))));
        std::fs::remove_file(&lock).unwrap();
        let elsewhere = temporary.path().join("elsewhere");
        std::os::unix::fs::symlink(&elsewhere, &lock).unwrap();
        assert!(matches!(organizations.list(), Err(RecordError::Io(_))));
        assert!(!elsewhere.exists());
    }

    #[test]
    fn a_forgotten_record_is_not_open_to_writes() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        assert!(stopping_at("placed", || {
            let _ = organizations.forget(&kept);
        }));
        // Before any write drops what is left of it.
        assert_eq!(
            organizations.open(kept.id()).map(|_| ()),
            Err(RecordError::Missing)
        );
    }

    #[test]
    fn forgetting_one_record_finishes_a_stopped_forget_of_another() {
        let (_temporary, organizations) = home();
        let first = organizations.add(joined("org-first")).unwrap();
        let second = organizations.add(joined("org-second")).unwrap();
        assert!(stopping_at("committed", || {
            let _ = organizations.forget(&first);
        }));
        organizations.forget(&second).unwrap();
        assert!(no_seals(&organizations, first.id()));
        assert!(!file(&organizations, &first).exists());
    }

    #[test]
    fn a_forget_stopped_at_any_step_is_finished_by_the_next_write() {
        for (point, decided) in [
            ("sealed", false),
            // Staged and sealed: like any write, reading finishes it.
            ("staged", true),
            ("committed", true),
            ("placed", true),
            ("dropped", true),
        ] {
            let (_temporary, organizations) = home();
            let other = organizations.add(joined("org-other")).unwrap();
            let kept = organizations.add(joined("org-harbor")).unwrap();
            let kept = advance(&organizations, &kept, 1).unwrap();
            assert!(stopping_at(point, || {
                let _ = organizations.forget(&kept);
            }));
            let found = organizations.find(&kept.joined().organization);
            if decided {
                // Forgotten: nothing lists it, and a write of any other
                // record drops what is left.
                assert_eq!(found, Ok(None), "{point}");
                advance(&organizations, &other, 1).unwrap();
                assert!(no_seals(&organizations, kept.id()), "{point}");
                assert!(!file(&organizations, &kept).exists(), "{point}");
                assert_eq!(organizations.forget(&kept), Err(RecordError::Missing));
            } else {
                // Never decided: the record is kept, and is forgotten when
                // asked again.
                assert_eq!(found, Ok(Some(kept.clone())), "{point}");
                organizations.forget(&kept).unwrap();
                assert!(no_seals(&organizations, kept.id()), "{point}");
            }
        }
    }

    #[test]
    fn a_state_another_program_writes_forgets_nothing() {
        let (_temporary, organizations) = home();
        let other = organizations.add(joined("org-other")).unwrap();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        saved["state"] = serde_json::json!("forgotten");
        std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
        // It fails its check, and a write drops nothing on its word.
        assert_eq!(
            organizations.find(&kept.joined().organization),
            Err(RecordError::Tampered)
        );
        advance(&organizations, &other, 1).unwrap();
        assert!(path.exists());
        assert!(holds(&organizations, &kept, 1));
    }

    #[test]
    fn a_forget_once_decided_is_never_undone() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let kept = advance(&organizations, &kept, 1).unwrap();
        let live = std::fs::read(file(&organizations, &kept)).unwrap();
        assert!(stopping_at("placed", || {
            let _ = organizations.forget(&kept);
        }));
        let forgotten = std::fs::read(file(&organizations, &kept)).unwrap();
        // The record as it was kept, put back: its seal went with the forget.
        std::fs::write(file(&organizations, &kept), &live).unwrap();
        assert_eq!(only(&organizations), Err(RecordError::Tampered));
        // The forgotten one put back is still forgotten, and is dropped.
        std::fs::write(file(&organizations, &kept), &forgotten).unwrap();
        assert_eq!(organizations.list(), Ok(Vec::new()));
        organizations.add(joined("org-harbor")).unwrap();
        assert!(no_seals(&organizations, kept.id()));
    }

    #[test]
    fn a_write_does_not_take_a_seal_another_program_deleted_for_done() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let keystore = organizations.keystore.clone();
        let id = kept.id().to_string();
        let mut result = None;
        hooked(
            "staged",
            move || Seal::remove(&keystore, &id, 1).unwrap(),
            || result = Some(advance(&organizations, &kept, 2)),
        );
        assert_eq!(
            result.unwrap(),
            Err(RecordError::Keystore(KeystoreError::Missing))
        );
        // The staged generation is taken back with its seal.
        assert!(!staged(&organizations, &kept).exists());
        assert!(no_seals(&organizations, kept.id()));
        assert_eq!(only(&organizations), Err(RecordError::Tampered));
    }

    #[test]
    fn a_write_whose_finish_fails_stops_until_it_can_be_finished() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        // The write happened and stopped before the staged file took the
        // record's place, and that place can't be taken now.
        assert!(stopping_at("committed", || {
            let _ = advance(&organizations, &kept, 5);
        }));
        let place = file(&organizations, &kept);
        std::fs::remove_file(&place).unwrap();
        std::fs::create_dir_all(place.join("blocking")).unwrap();
        assert!(matches!(only(&organizations), Err(RecordError::Io(_))));
        assert!(matches!(
            advance(&organizations, &kept, 6),
            Err(RecordError::Io(_))
        ));
        // Nothing was lost: once the place is free, the write it held is the
        // record.
        std::fs::remove_dir_all(&place).unwrap();
        let now = only(&organizations).unwrap();
        assert_eq!((now.generation, now.joined().progress.noticed), (2, 5));
    }

    #[test]
    fn a_staged_file_naming_another_organization_finds_nothing() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-y")).unwrap();
        std::fs::write(
            staged(&organizations, &kept),
            br#"{"joined":{"organization":"org-x"}}"#,
        )
        .unwrap();
        assert_eq!(organizations.find(&OrgId::new("org-x").unwrap()), Ok(None));
        assert_eq!(
            organizations.find(&OrgId::new("org-y").unwrap()),
            Ok(Some(kept))
        );
    }

    #[test]
    fn every_record_is_listed_and_an_unreadable_one_is_not_skipped() {
        let (_temporary, organizations) = home();
        let a = organizations.add(joined("org-a")).unwrap();
        organizations.add(joined("org-b")).unwrap();
        organizations.add(joined("org:with:colons")).unwrap();
        let named = |digit: &str| {
            organizations
                .directory
                .join(format!("{}.json", digit.repeat(32)))
        };
        let other_version = named("1");
        std::fs::write(&other_version, br#"{"version":1,"joined":{}}"#).unwrap();
        std::fs::write(named("2"), b"{\"version\":2,").unwrap();
        // A record copied under another record's name.
        std::fs::copy(file(&organizations, &a), named("3")).unwrap();
        // Not a record's name at all.
        std::fs::write(organizations.directory.join("notes.json"), b"{}").unwrap();

        let listed = organizations.list().unwrap();
        assert_eq!(listed.len(), 6);
        let mut names: Vec<_> = listed
            .iter()
            .filter_map(|record| record.as_ref().ok())
            .map(|kept| kept.joined().organization.as_str())
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["org-a", "org-b", "org:with:colons"]);
        let errors: Vec<_> = listed
            .iter()
            .filter_map(|record| record.as_ref().err())
            .collect();
        assert!(errors.contains(&&RecordError::Version(1)));
        assert!(errors.contains(&&RecordError::Misplaced));
        assert!(errors
            .iter()
            .any(|error| matches!(error, RecordError::Unreadable(_))));
        // Neither is touched.
        assert_eq!(
            std::fs::read(&other_version).unwrap(),
            br#"{"version":1,"joined":{}}"#
        );
    }

    #[test]
    fn a_record_no_host_could_have_given_is_refused() {
        let (_temporary, organizations) = home();
        let mut wrong = joined("org-harbor");
        wrong.host.fingerprint = "SHA256:short".into();
        assert_eq!(
            organizations.add(wrong),
            Err(RecordError::Invalid("fingerprint"))
        );
        let mut wrong = joined("org-harbor");
        wrong.host.server_id.clear();
        assert_eq!(organizations.add(wrong), Err(RecordError::Invalid("host")));
        let mut wrong = joined("org-harbor");
        wrong.device_key = wrong.person_key;
        assert_eq!(organizations.add(wrong), Err(RecordError::Invalid("keys")));
        let mut wrong = joined("org-harbor");
        wrong.keystore_class = Class::OsBound.name();
        assert_eq!(
            organizations.add(wrong),
            Err(RecordError::Invalid("keystoreClass"))
        );
        assert_eq!(organizations.list(), Ok(Vec::new()));
    }

    #[test]
    fn the_keys_of_a_checked_record_sign() {
        use dure_team::identity::{Credential, HostFingerprint, Opener, Session};

        let (_temporary, organizations) = home();
        let keys = OrganizationKeys::generate(&organizations.keystore).unwrap();
        let kept = organizations
            .add(Joined {
                person_key: *keys.person(),
                device_key: *keys.device(),
                ..joined("org-harbor")
            })
            .unwrap();
        let opened = organizations.keys(&kept).unwrap();
        let session = Session {
            organization: kept.joined().organization.clone(),
            host: HostFingerprint::new([7; 32]),
            exported: [9; 32],
        };
        let opener = Opener::Device(kept.joined().device.clone());
        let credential = Credential::sign(opener, &session, &opened, keys.device()).unwrap();
        assert!(credential.opens(&session, keys.device(), &opened));
    }

    #[test]
    fn the_seal_covers_the_version_and_a_record_sealed_as_version_2_reads() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        let written = std::fs::read_to_string(&path).unwrap();
        let version_now = format!("\"version\": {VERSION}");
        assert!(written.contains(&version_now));

        // Version 3 said to be 2: an older build would read it, and drop
        // what this one saw. Its seal says no.
        let as_2 = written.replacen(&version_now, "\"version\": 2", 1);
        std::fs::write(&path, &as_2).unwrap();
        assert_eq!(only(&organizations), Err(RecordError::Tampered));

        // A record that version 2 wrote and sealed reads as before.
        let saved: serde_json::Value = serde_json::from_str(&written).unwrap();
        let body = {
            let start = written.find("\"joined\": ").unwrap() + "\"joined\": ".len();
            let end = written.rfind(",\n  \"seal\"").unwrap();
            written[start..end].to_string()
        };
        let seal = Seal::read(&organizations.keystore, kept.id(), kept.generation).unwrap();
        let tag = seal.tag(Covered {
            version: 2,
            record: kept.id(),
            generation: kept.generation,
            state: "kept",
            body: body.as_bytes(),
        });
        let old_tag = saved["seal"].as_str().unwrap();
        std::fs::write(&path, as_2.replacen(old_tag, &tag, 1)).unwrap();
        assert_eq!(only(&organizations), Ok(kept.clone()));

        // A later version is not read at all.
        let later = format!("\"version\": {}", VERSION + 1);
        std::fs::write(&path, written.replacen(&version_now, &later, 1)).unwrap();
        assert_eq!(only(&organizations), Err(RecordError::Version(VERSION + 1)));
    }

    #[test]
    fn a_name_the_prompts_could_not_show_is_not_kept() {
        let (_temporary, organizations) = home();
        let unseen = Joined {
            name: "Harbor\u{200b}".into(),
            ..joined("org-harbor")
        };
        assert_eq!(organizations.add(unseen), Err(RecordError::Invalid("name")));
        let unnamed = Joined {
            name: String::new(),
            ..joined("org-harbor")
        };
        assert!(organizations.add(unnamed).is_ok());
    }

    #[test]
    fn a_record_version_5_wrote_reads_without_a_name() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        let written = std::fs::read_to_string(&path).unwrap();
        let version_now = format!("\"version\": {VERSION}");
        // As version 5 wrote and sealed it: without a name.
        let as_5 = written
            .replacen(&version_now, "\"version\": 5", 1)
            .replacen("\"name\":\"Harbor\",", "", 1)
            .replacen("\n    \"name\": \"Harbor\",", "", 1);
        assert!(!as_5.contains("\"name\""));
        let body = {
            let start = as_5.find("\"joined\": ").unwrap() + "\"joined\": ".len();
            let end = as_5.rfind(",\n  \"seal\"").unwrap();
            as_5[start..end].to_string()
        };
        let seal = Seal::read(&organizations.keystore, kept.id(), kept.generation).unwrap();
        let tag = seal.tag(Covered {
            version: 5,
            record: kept.id(),
            generation: kept.generation,
            state: "kept",
            body: body.as_bytes(),
        });
        let saved: serde_json::Value = serde_json::from_str(&written).unwrap();
        let old_tag = saved["seal"].as_str().unwrap();
        std::fs::write(&path, as_5.replacen(old_tag, &tag, 1)).unwrap();
        let read = only(&organizations).unwrap();
        assert_eq!(read.joined().name, "");
        assert_eq!(read.joined().organization, kept.joined().organization);
    }

    #[test]
    fn a_record_version_6_wrote_reads_without_invites() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        let written = std::fs::read_to_string(&path).unwrap();
        let version_now = format!("\"version\": {VERSION}");
        // As version 6 wrote and sealed it: without an owner's invites.
        let as_6 = written
            .replacen(&version_now, "\"version\": 6", 1)
            .replacen("\"invites\":[],", "", 1)
            .replacen("\n    \"invites\": [],", "", 1);
        assert!(!as_6.contains("\"invites\""));
        let body = {
            let start = as_6.find("\"joined\": ").unwrap() + "\"joined\": ".len();
            let end = as_6.rfind(",\n  \"seal\"").unwrap();
            as_6[start..end].to_string()
        };
        let seal = Seal::read(&organizations.keystore, kept.id(), kept.generation).unwrap();
        let tag = seal.tag(Covered {
            version: 6,
            record: kept.id(),
            generation: kept.generation,
            state: "kept",
            body: body.as_bytes(),
        });
        let saved: serde_json::Value = serde_json::from_str(&written).unwrap();
        let old_tag = saved["seal"].as_str().unwrap();
        std::fs::write(&path, as_6.replacen(old_tag, &tag, 1)).unwrap();
        let read = only(&organizations).unwrap();
        assert_eq!(read.joined().invites, Invites::default());
        assert_eq!(read.joined().name, kept.joined().name);
    }

    /// What a record holds and the state it is kept in are sealed together,
    /// and must fit: an organization's body is never read as a join's, nor
    /// the other way round.
    #[test]
    fn a_record_s_state_fits_what_it_holds() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        let written = std::fs::read_to_string(&path).unwrap();
        let as_join = written.replacen("\"state\": \"kept\"", "\"state\": \"joining\"", 1);
        assert_ne!(as_join, written);
        let body = {
            let start = as_join.find("\"joined\": ").unwrap() + "\"joined\": ".len();
            let end = as_join.rfind(",\n  \"seal\"").unwrap();
            as_join[start..end].to_string()
        };
        let seal = Seal::read(&organizations.keystore, kept.id(), kept.generation).unwrap();
        let tag = seal.tag(Covered {
            version: VERSION,
            record: kept.id(),
            generation: kept.generation,
            state: "joining",
            body: body.as_bytes(),
        });
        let saved: serde_json::Value = serde_json::from_str(&written).unwrap();
        let old_tag = saved["seal"].as_str().unwrap();
        std::fs::write(&path, as_join.replacen(old_tag, &tag, 1)).unwrap();
        assert!(matches!(
            organizations.find(&kept.joined().organization),
            Err(RecordError::Invalid("state"))
        ));
        assert!(organizations.joinings().unwrap().is_empty());
    }

    /// A record version 7 wrote, before joins this device runs were kept,
    /// reads as it was.
    #[test]
    fn a_record_version_7_wrote_reads() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        let written = std::fs::read_to_string(&path).unwrap();
        let as_7 = written.replacen(&format!("\"version\": {VERSION}"), "\"version\": 7", 1);
        let body = {
            let start = as_7.find("\"joined\": ").unwrap() + "\"joined\": ".len();
            let end = as_7.rfind(",\n  \"seal\"").unwrap();
            as_7[start..end].to_string()
        };
        let seal = Seal::read(&organizations.keystore, kept.id(), kept.generation).unwrap();
        let tag = seal.tag(Covered {
            version: 7,
            record: kept.id(),
            generation: kept.generation,
            state: "kept",
            body: body.as_bytes(),
        });
        let saved: serde_json::Value = serde_json::from_str(&written).unwrap();
        let old_tag = saved["seal"].as_str().unwrap();
        std::fs::write(&path, as_7.replacen(old_tag, &tag, 1)).unwrap();
        assert_eq!(only(&organizations).unwrap(), kept);
    }

    /// A record version 8 wrote, before the host's silence was kept, reads
    /// as one whose host was never silent.
    #[test]
    fn a_record_version_8_wrote_reads() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        let written = std::fs::read_to_string(&path).unwrap();
        let as_8 = written.replacen(&format!("\"version\": {VERSION}"), "\"version\": 8", 1);
        let start = as_8.find("\"joined\": ").unwrap() + "\"joined\": ".len();
        let end = as_8.rfind(",\n  \"seal\"").unwrap();
        let mut body: serde_json::Value = serde_json::from_str(&as_8[start..end]).unwrap();
        let progress = body["progress"].as_object_mut().unwrap();
        assert!(progress.remove("silentSince").is_some());
        let body = serde_json::to_string(&body).unwrap();
        let seal = Seal::read(&organizations.keystore, kept.id(), kept.generation).unwrap();
        let tag = seal.tag(Covered {
            version: 8,
            record: kept.id(),
            generation: kept.generation,
            state: "kept",
            body: body.as_bytes(),
        });
        let saved: serde_json::Value = serde_json::from_str(&written).unwrap();
        let old_tag = saved["seal"].as_str().unwrap();
        let as_8 = format!("{}{body}{}", &as_8[..start], &as_8[end..]);
        std::fs::write(&path, as_8.replacen(old_tag, &tag, 1)).unwrap();
        let read = only(&organizations).unwrap();
        assert_eq!(read, kept);
        assert_eq!(read.joined().progress.silent_since, None);
    }

    /// A record version 9 wrote, before the membership log was kept beside
    /// it, reads as one with no log kept yet: the next reading reads the log
    /// from the host, and keeps it from then on.
    #[test]
    fn a_record_version_9_wrote_reads() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        let written = std::fs::read_to_string(&path).unwrap();
        let as_9 = written.replacen(&format!("\"version\": {VERSION}"), "\"version\": 9", 1);
        let start = as_9.find("\"joined\": ").unwrap() + "\"joined\": ".len();
        let end = as_9.rfind(",\n  \"seal\"").unwrap();
        let mut body: serde_json::Value = serde_json::from_str(&as_9[start..end]).unwrap();
        let progress = body["progress"].as_object_mut().unwrap();
        assert!(progress.remove("log").is_some());
        let body = serde_json::to_string(&body).unwrap();
        let seal = Seal::read(&organizations.keystore, kept.id(), kept.generation).unwrap();
        let tag = seal.tag(Covered {
            version: 9,
            record: kept.id(),
            generation: kept.generation,
            state: "kept",
            body: body.as_bytes(),
        });
        let saved: serde_json::Value = serde_json::from_str(&written).unwrap();
        let old_tag = saved["seal"].as_str().unwrap();
        let as_9 = format!("{}{body}{}", &as_9[..start], &as_9[end..]);
        std::fs::write(&path, as_9.replacen(old_tag, &tag, 1)).unwrap();
        let read = only(&organizations).unwrap();
        assert_eq!(read, kept);
        assert_eq!(read.joined().progress.log, HeldMark::default());
    }

    #[test]
    fn the_file_is_the_contract_s_spelling() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(file(&organizations, &kept)).unwrap()).unwrap();
        let seal = saved["seal"].take();
        let seal = seal.as_str().unwrap();
        assert_eq!(seal.len(), 64);
        assert!(seal
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
        assert_eq!(
            saved,
            serde_json::json!({
                "version": VERSION,
                "id": kept.id(),
                "generation": 1,
                "state": "kept",
                "joined": {
                    "organization": "org-harbor",
                    "name": "Harbor",
                    "host": {
                        "relayEndpoint": "relay.example:443",
                        "serverId": "server-1",
                        "fingerprint": format!("SHA256:{}", "A".repeat(43)),
                    },
                    "rootKey": key(1).to_string(),
                    "principal": "prn-theo",
                    "device": "mdev-theo1",
                    "personKey": key(2).to_string(),
                    "deviceKey": key(3).to_string(),
                    "keystoreClass": "file",
                    "invites": [],
                    "progress": {
                        "uses": { "counted": 0, "unanswered": 0 },
                        "noticed": 0,
                        "told": 0,
                        "seen": { "tookEffect": [], "passedOver": [], "gone": [], "named": [] },
                        "head": { "seq": 0, "hash": "0".repeat(64) },
                        "held": { "count": 0, "tag": "" },
                        "pending": { "count": 0, "tag": "" },
                        "log": { "count": 0, "tag": "" },
                        "silentSince": null,
                    },
                },
                "seal": null,
            })
        );
    }

    /// Another program of the same user makes a keychain, puts a seal of
    /// its own in it under the record's seal name, points the default
    /// keychain at it and rewrites the record. A release without the app's
    /// access group reads its seals from the login keychain by path, so the
    /// rewrite fails its check; one with the group keeps them only in the
    /// protected keychain (#1441), which refuses a test build, since it
    /// holds no group. Run with `--ignored` under a disposable `HOME`: the
    /// test makes both keychains there, and stands one in for the login one.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "makes keychains and sets the default one, so it needs a disposable HOME"]
    fn a_default_keychain_another_program_set_is_never_read() {
        use security_framework::os::macos::keychain::SecKeychain;

        let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
        let account = crate::app_home::account_home().expect("the account's home");
        assert!(
            matches!(same_file::is_same_file(&home, &account), Ok(false)),
            "run under a disposable HOME, never the person's own"
        );
        // A default keychain set under a `HOME` without preferences doesn't
        // hold.
        std::fs::create_dir_all(home.join("Library").join("Preferences")).unwrap();
        let scratch = tempfile::tempdir_in(&home).unwrap();
        let keychain = |name: &str| {
            let path = scratch.path().join(name);
            let path_text = path.to_str().unwrap();
            for args in [
                vec!["create-keychain", "-p", "scratch", path_text],
                vec!["unlock-keychain", "-p", "scratch", path_text],
            ] {
                let made = std::process::Command::new("security").args(&args).status();
                assert!(made.unwrap().success(), "{args:?}");
            }
            path
        };
        // A scratch keychain whose name holds "login" does not unlock.
        let login = keychain("bound.keychain-db");
        let planted = keychain("planted.keychain-db");
        let _quiet = SecKeychain::disable_user_interaction().unwrap();

        let root = scratch.path().join("app");
        std::fs::create_dir_all(&root).unwrap();
        let build = |system, bound_keychain| Build {
            debug: true,
            system,
            entitled: false,
            bound_keychain,
        };
        let bound =
            Keystore::choose(&root, None, None, build(Class::OsBound, Some(login))).unwrap();
        let organizations = Organizations::new(&root, bound.clone());
        let keys = OrganizationKeys::generate(&bound).unwrap();
        let kept = organizations
            .add(Joined {
                person_key: *keys.person(),
                device_key: *keys.device(),
                keystore_class: Class::OsBound.name(),
                invites: Invites::default(),
                ..joined("org-harbor")
            })
            .unwrap();
        let kept = advance(&organizations, &kept, 1).unwrap();
        let genuine = std::fs::read(file(&organizations, &kept)).unwrap();

        // The other program's keychain becomes the default, with a seal of
        // its own under the record's seal name, and the record is rewritten
        // to match it.
        let set_default = std::process::Command::new("security")
            .args(["default-keychain", "-d", "user", "-s"])
            .arg(&planted)
            .status();
        assert!(set_default.unwrap().success());
        let other = Keystore::choose(&root, None, None, build(Class::OsUnbound, None)).unwrap();
        Seal::add(&other, kept.id(), kept.generation).unwrap();
        let forged_key = Seal::read(&other, kept.id(), kept.generation).ok().unwrap();
        let mut saved: serde_json::Value = serde_json::from_slice(&genuine).unwrap();
        saved["joined"]["rootKey"] = serde_json::json!(key(9).to_string());
        let body = serde_json::to_string(&saved["joined"]).unwrap();
        let covered = Covered {
            version: VERSION,
            record: kept.id(),
            generation: kept.generation,
            state: "kept",
            body: body.as_bytes(),
        };
        saved["seal"] = serde_json::json!(forged_key.tag(covered));
        std::fs::write(
            file(&organizations, &kept),
            serde_json::to_vec(&saved).unwrap(),
        )
        .unwrap();
        assert_eq!(only(&organizations), Err(RecordError::Tampered));

        // The genuine record still holds, and writes go on in the login
        // keychain whatever the default is.
        std::fs::write(file(&organizations, &kept), &genuine).unwrap();
        let next = advance(&organizations, &kept, 2).unwrap();
        assert_eq!(only(&organizations), Ok(next.clone()));
        organizations.forget(&next).unwrap();
        keys.forget().unwrap();
        assert!(no_seals(&organizations, kept.id()));

        // An entitled build keeps seals only in the protected keychain, so
        // it reads neither keychain file. A test build doesn't hold the
        // group, and is refused there.
        let entitled = Keystore::choose(
            &root,
            None,
            None,
            Build {
                entitled: true,
                ..build(
                    Class::OsBound,
                    Some(scratch.path().join("bound.keychain-db")),
                )
            },
        )
        .unwrap();
        assert!(matches!(
            Seal::read(&entitled, kept.id(), kept.generation),
            Err(Unsealed::Keystore(KeystoreError::Unavailable))
        ));
        assert_eq!(
            Seal::add(&entitled, kept.id(), kept.generation).err(),
            Some(KeystoreError::Unavailable)
        );
        Seal::remove(&other, kept.id(), kept.generation).unwrap();
    }

    /// A release that keeps keys in the data-protection keychain keeps its
    /// records in a folder of their own, and one that keeps them in the
    /// login keychain keeps them where they always were. Neither reads the
    /// other's: both are `os_bound`, and neither keychain holds the other's
    /// seals.
    #[cfg(target_os = "macos")]
    #[test]
    fn each_keychain_keeps_its_records_apart() {
        let temporary = tempfile::tempdir().unwrap();
        let records = |entitled| {
            let build = Build {
                debug: false,
                system: Class::OsBound,
                entitled,
                bound_keychain: None,
            };
            let keystore = Keystore::choose(temporary.path(), None, None, build).unwrap();
            assert_eq!(keystore.protected(), entitled);
            Organizations::new(temporary.path(), keystore)
                .directory()
                .to_path_buf()
        };
        let team = temporary.path().join("team");
        assert_eq!(records(true), team.join("organizations-protected"));
        assert_eq!(records(false), team.join("organizations"));
    }

    #[cfg(unix)]
    #[test]
    fn records_are_this_account_s_alone() {
        use std::os::unix::fs::PermissionsExt;

        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&organizations.directory), 0o700);
        assert_eq!(mode(&file(&organizations, &kept)), 0o600);
        assert_eq!(mode(&organizations.directory.join(".lock")), 0o600);
    }
}
