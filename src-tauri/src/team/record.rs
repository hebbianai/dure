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

use dure_team::id::{DeviceId, KeystoreClass, OrgId, PrincipalId};
use dure_team::identity::{KeyUses, PublicKey};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use super::keys::{KeysError, OrganizationKeys};
use super::keystore::{Class, Keystore, KeystoreError};
use super::seal::{Seal, Unsealed};

/// The file format's own version. Another one is left as it is.
const VERSION: u32 = 2;

/// One organization this device belongs to.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Joined {
    pub organization: OrgId,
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
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    /// The organization's log position this device has read through.
    pub cursor: u64,
    /// What it knows of how often its device key proved itself.
    pub uses: KeyUses,
}

impl Joined {
    /// A record this keystore can keep: its keys are kept here, and it
    /// names a host and two different keys.
    fn check(&self, keystore: &Keystore) -> Result<(), RecordError> {
        let host = &self.host;
        if host.relay_endpoint.is_empty() || host.server_id.is_empty() {
            return Err(RecordError::Invalid("host"));
        }
        if !dure_hub_protocol::fingerprint::is_fingerprint(&host.fingerprint) {
            return Err(RecordError::Invalid("fingerprint"));
        }
        if self.person_key == self.device_key {
            return Err(RecordError::Invalid("keys"));
        }
        if Class::named(&self.keystore_class) != Some(keystore.class()) {
            return Err(RecordError::Invalid("keystoreClass"));
        }
        Ok(())
    }
}

/// A record whose seal held when it was read or written. Only
/// [`Organizations`] makes one, and only one opens the keys it names.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Kept {
    id: String,
    generation: u64,
    joined: Joined,
}

impl Kept {
    /// The name this app filed the record under.
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn joined(&self) -> &Joined {
        &self.joined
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
}

impl fmt::Display for RecordError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exists => formatter.write_str("this device already holds the organization"),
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

/// The file as written. Its version comes first, so another version is known
/// before anything else in it is read. `joined` stays the bytes the seal
/// covers.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    version: u32,
    id: String,
    generation: u64,
    joined: Box<RawValue>,
    /// The seal's tag over `joined`, as this generation of this record.
    seal: String,
}

/// Where one record is, where its next generation waits, and the mark of a
/// record being dropped: one being forgotten, or one whose add stopped
/// before it existed. A marked record is not read, and the next write drops
/// it with every seal of its name.
struct Files {
    current: PathBuf,
    next: PathBuf,
    gone: PathBuf,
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
/// in between.
///
/// One write at a time, also across processes: a lock file in the
/// directory orders them, and reads wait for a write to end.
#[derive(Clone, Debug)]
pub struct Organizations {
    directory: PathBuf,
    keystore: Keystore,
}

impl Organizations {
    pub fn new(app_root: &Path, keystore: Keystore) -> Self {
        Self {
            directory: app_root.join("team").join("organizations"),
            keystore,
        }
    }

    /// Keeps the record of an organization this device just joined or
    /// created. An organization it already holds is never replaced: its id
    /// is the host's choice, and the keys made for it stay with the first.
    pub fn add(&self, joined: Joined) -> Result<Kept, RecordError> {
        joined.check(&self.keystore)?;
        let _lock = self.lock(Lock::Write)?;
        self.drop_marked()?;
        if self.holds(&joined.organization)? {
            return Err(RecordError::Exists);
        }
        let kept = next(new_id()?, 1, &joined)?;
        let files = self.files(&kept.id)?;
        // Marked before its seal is made, so a stop before the record exists
        // leaves nothing the next write does not drop.
        std::fs::File::create_new(&files.gone).map_err(io)?;
        let _ = sync_directory(&self.directory);
        crash_point("marked");
        self.stage(&kept).inspect_err(|_| {
            let _ = remove(&files.gone);
        })?;
        // The record exists from here.
        if let Err(error) = remove(&files.gone) {
            self.unstage(&kept);
            return Err(error);
        }
        crash_point("added");
        self.place(&kept);
        Ok(kept)
    }

    /// Every record in this home, in the order of their names. One that
    /// can't be read, or fails its check, is in the list as its error.
    pub fn list(&self) -> Result<Vec<Result<Kept, RecordError>>, RecordError> {
        let Some(_lock) = self.lock(Lock::Read)? else {
            return Ok(Vec::new());
        };
        Ok(self.ids()?.iter().map(|id| self.open(id)).collect())
    }

    /// The record of `organization`, compared byte for byte. A record that
    /// fails its check is that error if one of its files names the
    /// organization.
    pub fn find(&self, organization: &OrgId) -> Result<Option<Kept>, RecordError> {
        let Some(_lock) = self.lock(Lock::Read)? else {
            return Ok(None);
        };
        for id in self.ids()? {
            match self.open(&id) {
                Ok(kept) if kept.joined.organization == *organization => return Ok(Some(kept)),
                Ok(_) => {}
                Err(error) if self.names(&id, organization)? => return Err(error),
                Err(_) => {}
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
        self.drop_marked()?;
        let current = self.open(&kept.id)?;
        let mut joined = current.joined;
        let changed = change(&mut joined.progress);
        let next = next(current.id, current.generation + 1, &joined)?;
        self.stage(&next)?;
        // The write happens here. The seal was read a moment ago: if it is
        // not there to delete now, something else took it, and the older
        // file may still hold where it went.
        if let Err(error) = Seal::delete(&self.keystore, &next.id, current.generation) {
            self.unstage(&next);
            return Err(RecordError::Keystore(error));
        }
        crash_point("committed");
        self.place(&next);
        Ok((next, changed))
    }

    /// Deletes the record and its seal. Only a record whose seal holds is
    /// deleted: trusted state that fails its check drops nothing. A record
    /// that is not there is `Missing`, and nothing is deleted for it.
    pub fn forget(&self, kept: &Kept) -> Result<(), RecordError> {
        let _lock = self.lock(Lock::Write)?;
        // A forget of this record that stopped is finished here.
        if self.drop_marked()?.contains(&kept.id) {
            return Ok(());
        }
        self.open(&kept.id)?;
        let files = self.files(&kept.id)?;
        // Marked first: from here nothing reads the record or holds its
        // organization, and a stop is finished by the next write.
        std::fs::File::create(&files.gone).map_err(io)?;
        let _ = sync_directory(&self.directory);
        crash_point("marked");
        self.drop_record(&kept.id)
    }

    /// Drops every record marked to be dropped, and says which.
    fn drop_marked(&self) -> Result<Vec<String>, RecordError> {
        let marked = self.marked()?;
        for id in &marked {
            self.drop_record(id)?;
        }
        Ok(marked)
    }

    /// Deletes every seal of record `id`, then its files, the mark last. The
    /// record ends at the seals: without them no copy of it holds.
    fn drop_record(&self, id: &str) -> Result<(), RecordError> {
        let files = self.files(id)?;
        let generations = match self.keystore.seal_generations(id) {
            Ok(Some(listed)) => listed,
            // A store that lists nothing: the generations its own file holds
            // at, and the one after, which a write cut short may have left.
            // A file that does not hold names none, which on these classes
            // is their stated limit.
            Ok(None) => self
                .open_file(&files.current, id)
                .or_else(|_| self.open_file(&files.next, id))
                .map(|kept| vec![kept.generation, kept.generation + 1])
                .unwrap_or_default(),
            Err(error) => return Err(RecordError::Keystore(error)),
        };
        for generation in generations {
            Seal::remove(&self.keystore, id, generation).map_err(RecordError::Keystore)?;
        }
        crash_point("unsealed");
        for path in [&files.next, &files.current, &files.gone] {
            remove(path)?;
        }
        let _ = sync_directory(&self.directory);
        Ok(())
    }

    /// The record `id` as it is now. A staged generation that holds is the
    /// newest one: its write is finished before it is read, and until that
    /// succeeds the record is the error. A staged file that does not hold was
    /// undone, or is not this app's, and the record is its own file.
    fn open(&self, id: &str) -> Result<Kept, RecordError> {
        let files = self.files(id)?;
        match self.open_file(&files.next, id) {
            Ok(next) => self.finish(&next, &files).map(|()| next),
            Err(_) => self.open_file(&files.current, id),
        }
    }

    /// Reads one file and checks its seal before anything in it is used.
    fn open_file(&self, path: &Path, id: &str) -> Result<Kept, RecordError> {
        #[derive(Deserialize)]
        struct Version {
            version: u32,
        }
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(RecordError::Missing);
            }
            Err(error) => return Err(io(error)),
        };
        let Version { version } = serde_json::from_slice(&bytes).map_err(unreadable)?;
        if version != VERSION {
            return Err(RecordError::Version(version));
        }
        let saved: Saved = serde_json::from_slice(&bytes).map_err(unreadable)?;
        if saved.id != id {
            return Err(RecordError::Misplaced);
        }
        let joined: Joined = serde_json::from_str(saved.joined.get()).map_err(unreadable)?;
        // Another build's seal is another build's item: reading it could
        // make the system ask whether this build may.
        if Class::named(&joined.keystore_class) != Some(self.keystore.class()) {
            return Err(RecordError::OtherBuild);
        }
        let seal =
            Seal::read(&self.keystore, id, saved.generation).map_err(|error| match error {
                Unsealed::Broken => RecordError::Tampered,
                Unsealed::Keystore(error) => RecordError::Keystore(error),
            })?;
        let body = saved.joined.get().as_bytes();
        if !seal.holds(id, saved.generation, body, &saved.seal) {
            return Err(RecordError::Tampered);
        }
        joined.check(&self.keystore)?;
        Ok(Kept {
            id: saved.id,
            generation: saved.generation,
            joined,
        })
    }

    /// Writes `kept` beside its record, sealed with a new item of its
    /// generation. Undone if it fails.
    fn stage(&self, kept: &Kept) -> Result<(), RecordError> {
        let seal =
            Seal::add(&self.keystore, &kept.id, kept.generation).map_err(RecordError::Keystore)?;
        crash_point("sealed");
        self.write_staged(kept, &seal)
            .inspect_err(|_| self.unstage(kept))?;
        crash_point("staged");
        Ok(())
    }

    fn write_staged(&self, kept: &Kept, seal: &Seal) -> Result<(), RecordError> {
        let body = serde_json::to_string(&kept.joined).map_err(io)?;
        let saved = Saved {
            version: VERSION,
            id: kept.id.clone(),
            generation: kept.generation,
            seal: seal.tag(&kept.id, kept.generation, body.as_bytes()),
            joined: RawValue::from_string(body).map_err(io)?,
        };
        let mut bytes = serde_json::to_vec_pretty(&saved).map_err(io)?;
        bytes.push(b'\n');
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
        sync_directory(&self.directory)
    }

    /// Takes back a staged write that did not happen: its file, then its
    /// item.
    fn unstage(&self, kept: &Kept) {
        if let Ok(files) = self.files(&kept.id) {
            let _ = std::fs::remove_file(files.next);
        }
        let _ = Seal::remove(&self.keystore, &kept.id, kept.generation);
    }

    /// The staged file takes the record's place. The write has happened, so
    /// if this fails the next read does it.
    fn place(&self, kept: &Kept) {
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
    fn finish(&self, next: &Kept, files: &Files) -> Result<(), RecordError> {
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
            std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Peek>(&bytes).ok())
                .is_some_and(|peek| {
                    peek.joined.organization.as_bytes() == organization.as_str().as_bytes()
                })
        }))
    }

    /// The names of the records in this home, each once, in order. A record
    /// marked to be dropped is not one of them.
    fn ids(&self) -> Result<Vec<String>, RecordError> {
        let marked = self.marked()?;
        Ok(self
            .names_with(&["json", "next"])?
            .into_iter()
            .filter(|id| !marked.contains(id))
            .collect())
    }

    /// The records marked to be dropped.
    fn marked(&self) -> Result<Vec<String>, RecordError> {
        self.names_with(&["gone"])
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
            gone: file("gone"),
        })
    }

    /// Holds the directory's lock until dropped: shared to read, exclusive
    /// to write. A home with no records has nothing to read and gives no
    /// lock.
    fn lock(&self, lock: Lock) -> Result<Option<std::fs::File>, RecordError> {
        if matches!(lock, Lock::Read) && !self.directory.exists() {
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
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(self.directory.join(".lock")).map_err(io)?;
        match lock {
            Lock::Read => fs2::FileExt::lock_shared(&file),
            Lock::Write => fs2::FileExt::lock_exclusive(&file),
        }
        .map_err(io)?;
        Ok(Some(file))
    }
}

/// `joined` as generation `generation` of record `id`, as it reads back: a
/// hello still waiting is kept as one that went unanswered, since it never
/// will be once the app has quit.
fn next(id: String, generation: u64, joined: &Joined) -> Result<Kept, RecordError> {
    let body = serde_json::to_vec(joined).map_err(io)?;
    Ok(Kept {
        id,
        generation,
        joined: serde_json::from_slice(&body).map_err(io)?,
    })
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
mod tests {
    use std::ffi::OsStr;

    use dure_team::identity::Use;

    use super::super::keys::test_key as key;
    use super::super::keystore::{test_file_store, Build, Item};
    use super::*;

    fn joined(organization: &str) -> Joined {
        Joined {
            organization: OrgId::new(organization).unwrap(),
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

    fn at(cursor: u64) -> Progress {
        Progress {
            cursor,
            ..Progress::default()
        }
    }

    /// Moves the record's cursor to `cursor`.
    fn advance(
        organizations: &Organizations,
        kept: &Kept,
        cursor: u64,
    ) -> Result<Kept, RecordError> {
        organizations
            .update_progress(kept, |progress| progress.cursor = cursor)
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
    fn stopping_at(point: &'static str, run: impl FnOnce()) -> bool {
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
    fn stopped_before_the_write(organizations: &Organizations, kept: &Kept, cursor: u64) -> Kept {
        let joined = Joined {
            progress: at(cursor),
            ..kept.joined.clone()
        };
        let next = next(kept.id.clone(), kept.generation + 1, &joined).unwrap();
        organizations.stage(&next).unwrap();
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
            .update_progress(&kept, |progress| *progress = Progress { cursor: 42, uses })
            .unwrap();
        assert_eq!(next.generation, 2);
        assert_eq!(next.joined().progress.cursor, 42);
        assert_eq!(
            Joined {
                progress: harbor.progress,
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
                            .update_progress(&kept, |progress| progress.cursor += 1 + writer)
                            .unwrap();
                        organizations.list().unwrap().remove(0).unwrap();
                    }
                });
            }
        });
        let last = only(&organizations).unwrap();
        assert_eq!(last.generation, 21);
        // No change was lost in another.
        assert_eq!(last.joined().progress.cursor, 10 + 20);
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
                serde_json::json!({ "cursor": 0, "uses": { "counted": 9, "unanswered": 0 } }),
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
                assert_eq!(now.joined().progress.cursor, 9, "{point}");
                std::fs::write(file(&organizations, &kept), &older).unwrap();
                assert_eq!(only(&organizations), Err(RecordError::Tampered), "{point}");
            } else {
                // It never did: the record is as it was, and writes go on.
                assert_eq!(now, kept, "{point}");
                assert_eq!(advance(&organizations, &now, 9).unwrap().generation, 2);
            }
        }
    }

    /// The name of the record a stopped add or forget marked.
    fn marked_id(organizations: &Organizations) -> String {
        let marked = organizations.marked().unwrap();
        assert_eq!(marked.len(), 1);
        marked[0].clone()
    }

    fn no_seals(organizations: &Organizations, id: &str) -> bool {
        organizations.keystore.seal_generations(id) == Ok(Some(Vec::new()))
    }

    fn only_the_lock_is_left(organizations: &Organizations) -> bool {
        std::fs::read_dir(&organizations.directory)
            .unwrap()
            .all(|entry| entry.unwrap().file_name() == ".lock")
    }

    #[test]
    fn an_add_stopped_at_any_step_leaves_one_record_or_none() {
        for (point, kept) in [
            ("marked", false),
            ("sealed", false),
            ("staged", false),
            ("added", true),
            ("placed", true),
        ] {
            let (_temporary, organizations) = home();
            assert!(stopping_at(point, || {
                let _ = organizations.add(joined("org-harbor"));
            }));
            if kept {
                // Joining again before anything reads it: a staged record
                // holds its organization as one in place does.
                assert_eq!(
                    organizations.add(joined("org-harbor")),
                    Err(RecordError::Exists),
                    "{point}"
                );
            } else {
                // Nothing lists it, and the next write drops it whole.
                assert_eq!(organizations.list(), Ok(Vec::new()), "{point}");
                let left = marked_id(&organizations);
                organizations.add(joined("org-harbor")).unwrap();
                assert!(no_seals(&organizations, &left), "{point}");
                assert!(!organizations.files(&left).unwrap().next.exists());
            }
            assert!(only(&organizations).is_ok(), "{point}");
        }
    }

    #[test]
    fn a_forget_stopped_at_any_step_is_finished_by_the_next() {
        for point in ["marked", "unsealed"] {
            let (_temporary, organizations) = home();
            let kept = organizations.add(joined("org-harbor")).unwrap();
            let kept = advance(&organizations, &kept, 1).unwrap();
            assert!(stopping_at(point, || {
                let _ = organizations.forget(&kept);
            }));
            // Nothing lists it, and its organization is free.
            assert_eq!(organizations.list(), Ok(Vec::new()), "{point}");
            assert_eq!(organizations.find(&kept.joined().organization), Ok(None));
            organizations.forget(&kept).unwrap();
            assert!(no_seals(&organizations, kept.id()), "{point}");
            assert!(only_the_lock_is_left(&organizations), "{point}");
        }
    }

    #[test]
    fn a_stopped_forget_is_finished_by_any_write_and_stays_done() {
        let (_temporary, organizations) = home();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let kept = advance(&organizations, &kept, 1).unwrap();
        let copy = std::fs::read(file(&organizations, &kept)).unwrap();
        assert!(stopping_at("marked", || {
            let _ = organizations.forget(&kept);
        }));
        // Joining it again first drops the record whose forget stopped, so
        // the organization never has two records that hold.
        let again = organizations.add(joined("org-harbor")).unwrap();
        assert!(no_seals(&organizations, kept.id()));
        // A copy of the forgotten record put back holds nothing.
        std::fs::write(file(&organizations, &kept), &copy).unwrap();
        let listed = organizations.list().unwrap();
        assert!(listed.contains(&Ok(again)));
        assert!(listed.contains(&Err(RecordError::Tampered)));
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
        assert_eq!((now.generation, now.joined().progress.cursor), (2, 5));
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
                "version": 2,
                "id": kept.id(),
                "generation": 1,
                "joined": {
                    "organization": "org-harbor",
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
                    "progress": { "cursor": 0, "uses": { "counted": 0, "unanswered": 0 } },
                },
                "seal": null,
            })
        );
    }

    /// Another program of the same user makes a keychain, puts a seal of
    /// its own in it under the record's seal name, points the default
    /// keychain at it and rewrites the record. A build the system binds keys
    /// to reads its seals from the login keychain by path, so the rewrite
    /// fails its check. Run with `--ignored` under a disposable `HOME`: the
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
        saved["seal"] =
            serde_json::json!(forged_key.tag(kept.id(), kept.generation, body.as_bytes()));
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
