//! What this device keeps about each team organization it belongs to: who
//! the host is, whose key everything is checked against, who this device is
//! there, and how far it has read.
//!
//! The pins are set once, when the device joins or creates the organization,
//! and never change after: a host that wants other pins is another host.
//! Only the progress moves. Losing a record loses the workspace on this
//! device, so a record this build can't read is reported, never skipped.

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

use dure_team::id::{DeviceId, KeystoreClass, OrgId, PrincipalId};
use dure_team::identity::{KeyUses, PublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::keys::{KeysError, OrganizationKeys};
use super::keystore::Keystore;

/// The file format's own version. A newer one is left as it is.
const VERSION: u32 = 1;

/// One organization this device belongs to.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Joined {
    pub organization: OrgId,
    pub host: Host,
    /// The owner's person key: the root of everything this device verifies
    /// in the organization. A member pins it from the invite link, the owner
    /// at create.
    pub owner_key: PublicKey,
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
    /// The keys this record names, if this build keeps keys of their class.
    pub fn keys(&self, keystore: &Keystore) -> Result<OrganizationKeys, KeysError> {
        OrganizationKeys::open(
            keystore,
            &self.keystore_class,
            self.person_key,
            self.device_key,
        )
    }

    fn check(&self) -> Result<(), RecordError> {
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
        Ok(())
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum RecordError {
    /// This device already belongs to the organization.
    Exists,
    /// This device has no record of the organization.
    Missing,
    /// A newer Dure wrote it. It stays as it is.
    Newer(u32),
    /// The file names another organization than the one it is kept for.
    Misplaced,
    /// A field no host or device could have given.
    Invalid(&'static str),
    /// The file could not be read, parsed or written.
    Io(String),
}

impl fmt::Display for RecordError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exists => formatter.write_str("this device already belongs to the organization"),
            Self::Missing => formatter.write_str("this device has no record of the organization"),
            Self::Newer(version) => {
                write!(
                    formatter,
                    "the record was written by a newer Dure (version {version})"
                )
            }
            Self::Misplaced => formatter.write_str("the record is kept for another organization"),
            Self::Invalid(field) => write!(formatter, "the record's {field} is not valid"),
            Self::Io(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for RecordError {}

fn io(error: impl fmt::Display) -> RecordError {
    RecordError::Io(error.to_string())
}

/// The file as written: its version first, so a newer one is known before
/// anything else in it is read.
#[derive(Deserialize, Serialize)]
struct Saved<T> {
    version: u32,
    joined: T,
}

/// The records of one app home, one file for each organization.
///
/// Each write replaces a whole file, so a crash leaves the old record or the
/// new one. Writes to one organization's record come from one place at a
/// time; the device client keeps that order.
#[derive(Clone, Debug)]
pub struct Organizations {
    directory: PathBuf,
}

impl Organizations {
    pub fn in_app_root(app_root: &Path) -> Self {
        Self {
            directory: app_root.join("team").join("organizations"),
        }
    }

    /// Keeps the record of an organization this device just joined or
    /// created. It never replaces one: joining the same organization twice
    /// from one home would leave the first keys behind.
    pub fn add(&self, joined: &Joined) -> Result<(), RecordError> {
        joined.check()?;
        self.write(joined, |file, path| {
            file.persist_noclobber(path)
                .map(drop)
                .map_err(|error| match error.error.kind() {
                    std::io::ErrorKind::AlreadyExists => RecordError::Exists,
                    _ => io(error.error),
                })
        })
    }

    /// The record of `organization`, if this device has one.
    pub fn load(&self, organization: &OrgId) -> Result<Option<Joined>, RecordError> {
        let bytes = match std::fs::read(self.path(organization)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io(error)),
        };
        let joined = read(&bytes)?;
        if joined.organization != *organization {
            return Err(RecordError::Misplaced);
        }
        Ok(Some(joined))
    }

    /// Every record in this home, in the order of their files. One that
    /// can't be read is in the list as its error.
    pub fn list(&self) -> Result<Vec<Result<Joined, RecordError>>, RecordError> {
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
        Ok(files
            .iter()
            .map(|path| {
                let joined = read(&std::fs::read(path).map_err(io)?)?;
                if *path != self.path(&joined.organization) {
                    return Err(RecordError::Misplaced);
                }
                Ok(joined)
            })
            .collect())
    }

    /// Writes how far the device has come. The pins stay as they were added.
    pub fn record_progress(
        &self,
        organization: &OrgId,
        progress: Progress,
    ) -> Result<(), RecordError> {
        let joined = Joined {
            progress,
            ..self.load(organization)?.ok_or(RecordError::Missing)?
        };
        self.write(&joined, |file, path| {
            file.persist(path)
                .map(drop)
                .map_err(|error| io(error.error))
        })
    }

    /// Deletes the record. One that is already gone is deleted.
    pub fn forget(&self, organization: &OrgId) -> Result<(), RecordError> {
        match std::fs::remove_file(self.path(organization)) {
            Ok(()) => sync_directory(&self.directory),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io(error)),
        }
    }

    /// A file named by a hash of the organization's id: ids may hold
    /// characters some file systems refuse, and may be long.
    fn path(&self, organization: &OrgId) -> PathBuf {
        let digest = Sha256::digest(organization.as_str().as_bytes());
        let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        self.directory.join(format!("{name}.json"))
    }

    fn write(
        &self,
        joined: &Joined,
        place: impl FnOnce(tempfile::NamedTempFile, &Path) -> Result<(), RecordError>,
    ) -> Result<(), RecordError> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.directory).map_err(io)?;

        let saved = Saved {
            version: VERSION,
            joined,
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
        place(file, &self.path(&joined.organization))?;
        sync_directory(&self.directory)
    }
}

fn read(bytes: &[u8]) -> Result<Joined, RecordError> {
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    let Version { version } = serde_json::from_slice(bytes).map_err(io)?;
    if version != VERSION {
        return Err(RecordError::Newer(version));
    }
    let Saved { joined, .. } = serde_json::from_slice::<Saved<Joined>>(bytes).map_err(io)?;
    joined.check()?;
    Ok(joined)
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
    use super::*;

    fn joined(organization: &str) -> Joined {
        Joined {
            organization: OrgId::new(organization).unwrap(),
            host: Host {
                relay_endpoint: "relay.example:443".into(),
                server_id: "server-1".into(),
                fingerprint: format!("SHA256:{}", "A".repeat(43)),
            },
            owner_key: PublicKey::new([1; 32]),
            principal: PrincipalId::new("prn-theo").unwrap(),
            device: DeviceId::new("mdev-theo1").unwrap(),
            person_key: PublicKey::new([2; 32]),
            device_key: PublicKey::new([3; 32]),
            keystore_class: KeystoreClass::new("os_bound").unwrap(),
            progress: Progress::default(),
        }
    }

    fn organizations() -> (tempfile::TempDir, Organizations) {
        let temporary = tempfile::tempdir().unwrap();
        let organizations = Organizations::in_app_root(temporary.path());
        (temporary, organizations)
    }

    #[test]
    fn a_record_is_added_once_and_read_back_whole() {
        let (_temporary, organizations) = organizations();
        let harbor = joined("org-harbor");
        assert_eq!(organizations.load(&harbor.organization), Ok(None));
        organizations.add(&harbor).unwrap();
        assert_eq!(
            organizations.load(&harbor.organization),
            Ok(Some(harbor.clone()))
        );

        let mut again = joined("org-harbor");
        again.device_key = PublicKey::new([9; 32]);
        assert_eq!(organizations.add(&again), Err(RecordError::Exists));
        assert_eq!(organizations.load(&harbor.organization), Ok(Some(harbor)));
    }

    #[test]
    fn progress_moves_and_the_pins_stay() {
        let (_temporary, organizations) = organizations();
        let harbor = joined("org-harbor");
        organizations.add(&harbor).unwrap();

        let mut uses = KeyUses::default();
        let hello = uses.send();
        assert!(!uses.opened(hello, 1));
        let _waiting = uses.send();
        let progress = Progress { cursor: 42, uses };
        organizations
            .record_progress(&harbor.organization, progress)
            .unwrap();

        let loaded = organizations.load(&harbor.organization).unwrap().unwrap();
        assert_eq!(loaded.progress.cursor, 42);
        assert_eq!(
            Joined {
                progress: harbor.progress,
                ..loaded.clone()
            },
            harbor
        );
        // A hello that was under way when the app quit still explains a use.
        let mut uses = loaded.progress.uses;
        let hello = uses.send();
        assert!(!uses.opened(hello, 3));
    }

    #[test]
    fn a_forgotten_organization_gets_no_progress() {
        let (_temporary, organizations) = organizations();
        let harbor = joined("org-harbor");
        organizations.add(&harbor).unwrap();
        organizations.forget(&harbor.organization).unwrap();
        organizations.forget(&harbor.organization).unwrap();
        assert_eq!(
            organizations.record_progress(&harbor.organization, Progress::default()),
            Err(RecordError::Missing)
        );
        assert_eq!(organizations.load(&harbor.organization), Ok(None));
        assert_eq!(organizations.list(), Ok(Vec::new()));
    }

    #[test]
    fn every_record_is_listed_and_an_unreadable_one_is_not_skipped() {
        let (_temporary, organizations) = organizations();
        assert_eq!(organizations.list(), Ok(Vec::new()));
        for organization in ["org-a", "org-b", "org:with:colons"] {
            organizations.add(&joined(organization)).unwrap();
        }
        let newer = organizations.path(&OrgId::new("org-newer").unwrap());
        std::fs::write(&newer, br#"{"version":2,"joined":{}}"#).unwrap();
        let broken = organizations.path(&OrgId::new("org-broken").unwrap());
        std::fs::write(&broken, b"{\"version\":1,").unwrap();
        // A record copied under another organization's name.
        let copied = organizations.path(&OrgId::new("org-copied").unwrap());
        std::fs::copy(organizations.path(&OrgId::new("org-a").unwrap()), &copied).unwrap();

        let listed = organizations.list().unwrap();
        assert_eq!(listed.len(), 6);
        let mut names: Vec<_> = listed
            .iter()
            .filter_map(|record| record.as_ref().ok())
            .map(|joined| joined.organization.as_str())
            .collect();
        names.sort_unstable();
        assert_eq!(names, ["org-a", "org-b", "org:with:colons"]);
        let errors: Vec<_> = listed
            .iter()
            .filter_map(|record| record.as_ref().err())
            .collect();
        assert!(errors.contains(&&RecordError::Newer(2)));
        assert!(errors.contains(&&RecordError::Misplaced));
        assert!(errors
            .iter()
            .any(|error| matches!(error, RecordError::Io(_))));

        assert_eq!(
            organizations.load(&OrgId::new("org-newer").unwrap()),
            Err(RecordError::Newer(2))
        );
        assert_eq!(
            organizations.load(&OrgId::new("org-copied").unwrap()),
            Err(RecordError::Misplaced)
        );
        // Neither is touched.
        assert_eq!(
            std::fs::read(&newer).unwrap(),
            br#"{"version":2,"joined":{}}"#
        );
    }

    #[test]
    fn a_record_no_host_could_have_given_is_refused() {
        let (_temporary, organizations) = organizations();
        let mut wrong = joined("org-harbor");
        wrong.host.fingerprint = "SHA256:short".into();
        assert_eq!(
            organizations.add(&wrong),
            Err(RecordError::Invalid("fingerprint"))
        );
        let mut wrong = joined("org-harbor");
        wrong.host.server_id.clear();
        assert_eq!(organizations.add(&wrong), Err(RecordError::Invalid("host")));
        let mut wrong = joined("org-harbor");
        wrong.device_key = wrong.person_key;
        assert_eq!(organizations.add(&wrong), Err(RecordError::Invalid("keys")));
        assert_eq!(organizations.list(), Ok(Vec::new()));
    }

    #[test]
    fn the_file_is_the_contract_s_spelling() {
        let (_temporary, organizations) = organizations();
        let harbor = joined("org-harbor");
        organizations.add(&harbor).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(
            &std::fs::read(organizations.path(&harbor.organization)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            saved,
            serde_json::json!({
                "version": 1,
                "joined": {
                    "organization": "org-harbor",
                    "host": {
                        "relayEndpoint": "relay.example:443",
                        "serverId": "server-1",
                        "fingerprint": format!("SHA256:{}", "A".repeat(43)),
                    },
                    "ownerKey": "01".repeat(32),
                    "principal": "prn-theo",
                    "device": "mdev-theo1",
                    "personKey": "02".repeat(32),
                    "deviceKey": "03".repeat(32),
                    "keystoreClass": "os_bound",
                    "progress": { "cursor": 0, "uses": { "counted": 0, "unanswered": 0 } },
                },
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn records_are_this_account_s_alone() {
        use std::os::unix::fs::PermissionsExt;

        let (_temporary, organizations) = organizations();
        let harbor = joined("org-harbor");
        organizations.add(&harbor).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&organizations.directory), 0o700);
        assert_eq!(mode(&organizations.path(&harbor.organization)), 0o600);
    }
}
