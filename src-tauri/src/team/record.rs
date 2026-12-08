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
/// before anything else in it is read.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    version: u32,
    id: String,
    generation: u64,
    joined: Joined,
    /// The seal's tag over `joined` as this generation of this record.
    seal: String,
}

/// The records of one app home, sealed in its keystore.
///
/// Each write replaces a whole file, so a crash leaves the old record or the
/// new one. Writes to one record come from one place at a time; the device
/// client keeps that order.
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
        if self.holds(&joined.organization)? {
            return Err(RecordError::Exists);
        }
        let kept = Kept {
            id: new_id()?,
            generation: 1,
            joined: as_saved(&joined)?,
        };
        let seal =
            Seal::add(&self.keystore, &kept.id, kept.generation).map_err(RecordError::Keystore)?;
        self.write(&kept, &seal, |file, path| {
            file.persist_noclobber(path)
                .map(drop)
                .map_err(|error| io(error.error))
        })
        .inspect_err(|_| {
            let _ = Seal::remove(&self.keystore, &kept.id, kept.generation);
        })?;
        Ok(kept)
    }

    /// Every record in this home, in the order of their files. One that
    /// can't be read, or fails its check, is in the list as its error.
    pub fn list(&self) -> Result<Vec<Result<Kept, RecordError>>, RecordError> {
        Ok(self.files()?.iter().map(|path| self.open(path)).collect())
    }

    /// The record of `organization`, compared byte for byte. One that names
    /// it and fails its check is that error.
    pub fn find(&self, organization: &OrgId) -> Result<Option<Kept>, RecordError> {
        for path in self.files()? {
            if names(&path, organization) {
                return self.open(&path).map(Some);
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

    /// Writes how far the device has come, as the next generation of the
    /// record as it is kept now. The pins stay as they were added.
    pub fn record_progress(&self, kept: &Kept, progress: Progress) -> Result<Kept, RecordError> {
        let current = self.open(&self.path(&kept.id)?)?;
        let next = Kept {
            generation: current.generation + 1,
            joined: as_saved(&Joined {
                progress,
                ..current.joined
            })?,
            id: current.id,
        };
        let seal =
            Seal::add(&self.keystore, &next.id, next.generation).map_err(RecordError::Keystore)?;
        self.write(&next, &seal, |file, path| {
            file.persist(path)
                .map(drop)
                .map_err(|error| io(error.error))
        })
        .inspect_err(|_| {
            let _ = Seal::remove(&self.keystore, &next.id, next.generation);
        })?;
        // Until this item is gone the older file still holds; reading the
        // record deletes it again if this fails.
        let _ = Seal::remove(&self.keystore, &next.id, current.generation);
        Ok(next)
    }

    /// Deletes the record and its seal. Only a record whose seal holds is
    /// deleted: trusted state that fails its check drops nothing.
    pub fn forget(&self, kept: &Kept) -> Result<(), RecordError> {
        let path = self.path(&kept.id)?;
        let generation = match self.open(&path) {
            Ok(current) => current.generation,
            Err(RecordError::Io(_)) if !path.exists() => kept.generation,
            Err(error) => return Err(error),
        };
        match std::fs::remove_file(&path) {
            Ok(()) => sync_directory(&self.directory)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io(error)),
        }
        // A write cut short may have left the next generation's item.
        for generation in [generation, generation + 1] {
            Seal::remove(&self.keystore, &kept.id, generation).map_err(RecordError::Keystore)?;
        }
        Ok(())
    }

    fn holds(&self, organization: &OrgId) -> Result<bool, RecordError> {
        Ok(self.files()?.iter().any(|path| names(path, organization)))
    }

    fn files(&self) -> Result<Vec<PathBuf>, RecordError> {
        let entries = match std::fs::read_dir(&self.directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io(error)),
        };
        let mut files = entries
            .map(|entry| entry.map(|entry| entry.path()).map_err(io))
            .collect::<Result<Vec<_>, _>>()?;
        files.retain(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        });
        files.sort();
        Ok(files)
    }

    /// Reads a record and checks its seal before anything in it is used.
    fn open(&self, path: &Path) -> Result<Kept, RecordError> {
        #[derive(Deserialize)]
        struct Version {
            version: u32,
        }
        let bytes = std::fs::read(path).map_err(io)?;
        let Version { version } = serde_json::from_slice(&bytes).map_err(unreadable)?;
        if version != VERSION {
            return Err(RecordError::Version(version));
        }
        let saved: Saved = serde_json::from_slice(&bytes).map_err(unreadable)?;
        if !is_id(&saved.id) || self.path(&saved.id)? != path {
            return Err(RecordError::Misplaced);
        }
        // Another build's seal is another build's item: reading it could
        // make the system ask whether this build may.
        if Class::named(&saved.joined.keystore_class) != Some(self.keystore.class()) {
            return Err(RecordError::OtherBuild);
        }
        let seal =
            Seal::read(&self.keystore, &saved.id, saved.generation).map_err(
                |error| match error {
                    Unsealed::Broken => RecordError::Tampered,
                    Unsealed::Keystore(error) => RecordError::Keystore(error),
                },
            )?;
        let body = serde_json::to_vec(&saved.joined).map_err(io)?;
        if !seal.holds(&saved.id, saved.generation, &body, &saved.seal) {
            return Err(RecordError::Tampered);
        }
        saved.joined.check(&self.keystore)?;
        if saved.generation > 1 {
            let _ = Seal::remove(&self.keystore, &saved.id, saved.generation - 1);
        }
        Ok(Kept {
            id: saved.id,
            generation: saved.generation,
            joined: saved.joined,
        })
    }

    fn path(&self, id: &str) -> Result<PathBuf, RecordError> {
        if !is_id(id) {
            return Err(RecordError::Misplaced);
        }
        Ok(self.directory.join(format!("{id}.json")))
    }

    fn write(
        &self,
        kept: &Kept,
        seal: &Seal,
        place: impl FnOnce(tempfile::NamedTempFile, &Path) -> Result<(), RecordError>,
    ) -> Result<(), RecordError> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.directory).map_err(io)?;

        let body = serde_json::to_vec(&kept.joined).map_err(io)?;
        let saved = Saved {
            version: VERSION,
            id: kept.id.clone(),
            generation: kept.generation,
            joined: kept.joined.clone(),
            seal: seal.tag(&kept.id, kept.generation, &body),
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
        place(file, &self.path(&kept.id)?)?;
        sync_directory(&self.directory)
    }
}

/// The record as it reads back. A hello still waiting is kept as one that
/// went unanswered, since it never will be once the app has quit.
fn as_saved(joined: &Joined) -> Result<Joined, RecordError> {
    let body = serde_json::to_vec(joined).map_err(io)?;
    serde_json::from_slice(&body).map_err(io)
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

/// Whether the file at `path` names `organization`, whatever else is in it
/// and whether or not its seal holds.
fn names(path: &Path, organization: &OrgId) -> bool {
    #[derive(Deserialize)]
    struct Peek {
        joined: Named,
    }
    #[derive(Deserialize)]
    struct Named {
        organization: String,
    }
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Peek>(&bytes).ok())
        .is_some_and(|peek| peek.joined.organization.as_bytes() == organization.as_str().as_bytes())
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
    fn organizations() -> (tempfile::TempDir, Organizations) {
        let (temporary, keystore) = test_file_store();
        let organizations = Organizations::new(temporary.path(), keystore);
        (temporary, organizations)
    }

    fn file(organizations: &Organizations, kept: &Kept) -> PathBuf {
        organizations.path(kept.id()).unwrap()
    }

    fn only(organizations: &Organizations) -> Result<Kept, RecordError> {
        let mut listed = organizations.list().unwrap();
        assert_eq!(listed.len(), 1);
        listed.remove(0)
    }

    /// Changes one field of the file's record, as another program could.
    fn change(path: &Path, field: &str, value: serde_json::Value) {
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        saved["joined"][field] = value;
        std::fs::write(path, serde_json::to_vec(&saved).unwrap()).unwrap();
    }

    #[test]
    fn a_record_is_added_once_and_read_back_whole() {
        let (_temporary, organizations) = organizations();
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
    fn a_record_is_filed_under_a_name_the_app_made() {
        let (_temporary, organizations) = organizations();
        let first = organizations.add(joined("org-harbor")).unwrap();
        let second = organizations.add(joined("ORG-HARBOR")).unwrap();
        for kept in [&first, &second] {
            assert!(is_id(kept.id()));
            let name = file(&organizations, kept);
            assert_eq!(name.file_stem(), Some(OsStr::new(kept.id())));
            assert!(!name.to_string_lossy().contains("harbor"));
            assert!(!name.to_string_lossy().contains("HARBOR"));
        }
        assert_ne!(first.id(), second.id());
        assert_eq!(organizations.list().unwrap().len(), 2);
    }

    #[test]
    fn progress_moves_the_generation_and_the_pins_stay() {
        let (_temporary, organizations) = organizations();
        let harbor = joined("org-harbor");
        let kept = organizations.add(harbor.clone()).unwrap();

        let mut uses = KeyUses::default();
        let hello = uses.send();
        assert_eq!(uses.opened(hello, 1), Use::Own);
        let _waiting = uses.send();
        let progress = Progress { cursor: 42, uses };
        let next = organizations.record_progress(&kept, progress).unwrap();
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
        // The first generation's seal is gone.
        assert!(Seal::read(&organizations.keystore, kept.id(), 1).is_err());

        // A hello that was under way when the app quit still explains a use.
        let mut uses = only(&organizations).unwrap().joined().progress.uses;
        let hello = uses.send();
        assert_eq!(uses.opened(hello, 3), Use::Own);
    }

    #[test]
    fn an_older_copy_put_back_fails_its_check() {
        let (_temporary, organizations) = organizations();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        let older = std::fs::read(&path).unwrap();
        let progress = Progress {
            cursor: 7,
            ..Progress::default()
        };
        organizations.record_progress(&kept, progress).unwrap();
        std::fs::write(&path, older).unwrap();
        assert_eq!(only(&organizations), Err(RecordError::Tampered));
        assert_eq!(
            organizations.find(&kept.joined().organization),
            Err(RecordError::Tampered)
        );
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
            let (_temporary, organizations) = organizations();
            let kept = organizations.add(joined("org-harbor")).unwrap();
            change(&file(&organizations, &kept), field, value);
            assert_eq!(only(&organizations), Err(RecordError::Tampered), "{field}");
        }

        // The generation is covered too.
        let (_temporary, organizations) = organizations();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        organizations
            .record_progress(&kept, Progress::default())
            .unwrap();
        let path = file(&organizations, &kept);
        let mut saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        saved["generation"] = serde_json::json!(1);
        std::fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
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
                let (_temporary, organizations) = organizations();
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
        let (_temporary, organizations) = organizations();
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
        let (_temporary, organizations) = organizations();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let path = file(&organizations, &kept);
        change(&path, "rootKey", serde_json::json!(key(9).to_string()));
        // `keys` takes a `Kept`, and no checked record is to be had.
        assert_eq!(only(&organizations), Err(RecordError::Tampered));
        assert_eq!(organizations.forget(&kept), Err(RecordError::Tampered));
        assert!(path.exists());
        assert!(Seal::read(&organizations.keystore, kept.id(), 1).is_ok());
    }

    #[test]
    fn a_record_of_another_build_is_not_read() {
        let (temporary, organizations) = organizations();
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
            },
        )
        .unwrap();
        let other = Organizations::new(temporary.path(), system);
        assert_eq!(only(&other), Err(RecordError::OtherBuild));
    }

    #[test]
    fn a_write_cut_short_is_made_again() {
        let (_temporary, organizations) = organizations();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        // The next generation's item is there, and the file never got it.
        Seal::add(&organizations.keystore, kept.id(), 2).unwrap();
        assert_eq!(only(&organizations), Ok(kept.clone()));
        let progress = Progress {
            cursor: 3,
            ..Progress::default()
        };
        let next = organizations.record_progress(&kept, progress).unwrap();
        assert_eq!(only(&organizations), Ok(next));
    }

    #[test]
    fn a_forgotten_record_and_its_seal_are_gone() {
        let (_temporary, organizations) = organizations();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let next = organizations
            .record_progress(&kept, Progress::default())
            .unwrap();
        // A stale `Kept` forgets the record as it is now.
        organizations.forget(&kept).unwrap();
        organizations.forget(&kept).unwrap();
        assert_eq!(organizations.list(), Ok(Vec::new()));
        assert!(Seal::read(&organizations.keystore, kept.id(), next.generation).is_err());
        assert!(matches!(
            organizations.record_progress(&next, Progress::default()),
            Err(RecordError::Io(_))
        ));
        // The organization can be added again.
        organizations.add(joined("org-harbor")).unwrap();
    }

    #[test]
    fn every_record_is_listed_and_an_unreadable_one_is_not_skipped() {
        let (_temporary, organizations) = organizations();
        let a = organizations.add(joined("org-a")).unwrap();
        organizations.add(joined("org-b")).unwrap();
        organizations.add(joined("org:with:colons")).unwrap();
        let other_version = organizations
            .directory
            .join(format!("{}.json", "1".repeat(32)));
        std::fs::write(&other_version, br#"{"version":1,"joined":{}}"#).unwrap();
        let broken = organizations
            .directory
            .join(format!("{}.json", "2".repeat(32)));
        std::fs::write(&broken, b"{\"version\":2,").unwrap();
        // A record copied under another record's name.
        let copied = organizations
            .directory
            .join(format!("{}.json", "3".repeat(32)));
        std::fs::copy(file(&organizations, &a), &copied).unwrap();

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
        let (_temporary, organizations) = organizations();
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

        let (_temporary, organizations) = organizations();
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
        let (_temporary, organizations) = organizations();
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

    #[cfg(unix)]
    #[test]
    fn records_are_this_account_s_alone() {
        use std::os::unix::fs::PermissionsExt;

        let (_temporary, organizations) = organizations();
        let kept = organizations.add(joined("org-harbor")).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&organizations.directory), 0o700);
        assert_eq!(mode(&file(&organizations, &kept)), 0o600);
    }
}
