//! Where the organizations this backend hosts are kept:
//! `<DURE_HOME>/team/hosted/<org-id>/`, one owner-only directory each,
//! holding the store's file.
//!
//! The desktop app keeps what it holds as a member beside them, in
//! `team/organizations/` (#1422). Each owner lists only its own directory.
//!
//! # Pinned to its id
//!
//! A directory is named for its organization, and the store's file holds the
//! same id. An organization is opened only under the id its directory names,
//! and the store refuses a file that holds another: a directory renamed or
//! copied over another organization's is refused, never served as that one.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use dure_team::id::{ClientId, DeviceId, OrgId, PrincipalId};
use serde::{Deserialize, Serialize};

use crate::{ControlPlaneError, assert_owner_directory, ensure_owner_subdirectory, private_record};

/// Beside an organization's store: which request of the home owner's app
/// asked for it, and when.
const CREATED: &str = "created.json";

/// What the home owner's host operations did, one JSON object a line, beside
/// the hosted organizations.
const HOME_AUDIT: &str = "home-audit.jsonl";

/// How an organization was asked for.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Created {
    pub(crate) client_id: ClientId,
    pub(crate) at_ms: i64,
}

/// One host operation of the home owner, as the home audit keeps it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Audited {
    pub(crate) at_ms: i64,
    pub(crate) operation: String,
    pub(crate) organization: OrgId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) client_id: Option<ClientId>,
    /// For what a device signed, the seal and the unfreeze: who signed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) by: Option<Signer>,
}

/// The device a verified attestation names, and the principal that device is
/// on record for, if the store could say.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Signer {
    pub(crate) device: DeviceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) principal: Option<PrincipalId>,
}

/// The path below `DURE_HOME`, one directory at a time.
const DIRECTORIES: [&str; 2] = ["team", "hosted"];

/// The organizations kept in one `DURE_HOME`.
#[derive(Clone, Debug)]
pub(crate) struct TeamHome {
    dure_home: PathBuf,
}

/// Why an organization's directory cannot be opened.
#[derive(Debug)]
pub(crate) enum NotKept {
    /// There is none: no organization by that id is kept here.
    Missing,
    /// There is one, and it is refused, for this reason.
    Refused(String),
}

/// Whether `organization` is spelled as this host names the organizations it
/// makes: `org-` and 32 lowercase hexadecimal digits. Only such a name is
/// looked for on disk: a file system that does not tell letter cases apart
/// would otherwise find an organization under another spelling of its id,
/// and tell whoever asked that it is there.
pub(crate) fn minted(organization: &OrgId) -> bool {
    let digits = organization.as_str().strip_prefix("org-");
    digits.is_some_and(|digits| {
        digits.len() == 32
            && digits
                .bytes()
                .all(|digit| matches!(digit, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// What a deleted organization's directory is named while it is removed.
/// No id begins so, so a delete that stops half way leaves nothing anyone
/// can open as an organization, and the next host takes it away.
const TOMBSTONE: &str = ".deleted-";

impl TeamHome {
    pub(crate) fn in_dure_home(dure_home: &Path) -> Self {
        Self {
            dure_home: dure_home.to_path_buf(),
        }
    }

    /// Whether the host of this home takes test keys, as `test_keys` rules.
    pub(crate) fn takes_test_keys(&self) -> bool {
        super::test_keys::taken(&self.dure_home)
    }

    /// The directory that holds every organization, once each directory on
    /// the way is known to be its owner's alone and no link. `None` when
    /// none was made yet.
    fn parent(&self) -> Result<Option<PathBuf>, ControlPlaneError> {
        let mut directory = self.dure_home.clone();
        for name in DIRECTORIES {
            directory.push(name);
            match owner_only(&directory) {
                Err(NotKept::Missing) => return Ok(None),
                Err(NotKept::Refused(why)) => return Err(ControlPlaneError::Message(why)),
                Ok(()) => {}
            }
        }
        Ok(Some(directory))
    }

    /// The organizations kept here. An entry not named for an organization
    /// is none, and is left as it is. Reading makes nothing.
    pub(crate) fn kept(&self) -> Result<Vec<OrgId>, ControlPlaneError> {
        let Some(parent) = self.parent()? else {
            return Ok(Vec::new());
        };
        let mut kept = Vec::new();
        for entry in fs::read_dir(parent)? {
            let name = entry?.file_name();
            let named = name.to_str().and_then(|name| OrgId::new(name).ok());
            if let Some(organization) = named.filter(minted) {
                kept.push(organization);
            }
        }
        kept.sort();
        Ok(kept)
    }

    /// The directory of `organization`, once it is known to be one this host
    /// may open. An id spelled other than this host makes them is none it
    /// keeps, whatever the disk holds under that name.
    pub(crate) fn directory_of(&self, organization: &OrgId) -> Result<PathBuf, NotKept> {
        if !minted(organization) {
            return Err(NotKept::Missing);
        }
        let parent = match self.parent() {
            Ok(Some(parent)) => parent,
            Ok(None) => return Err(NotKept::Missing),
            // Nothing in a home others can reach is served. Still, an id
            // nobody hosts here is told from one that is, so that what a
            // caller made up is never taken for the host's own failure.
            Err(error) => {
                let unchecked = DIRECTORIES
                    .iter()
                    .fold(self.dure_home.clone(), |path, name| path.join(name));
                let there = fs::symlink_metadata(unchecked.join(organization.as_str()));
                return Err(match there {
                    Err(missing) if missing.kind() == std::io::ErrorKind::NotFound => {
                        NotKept::Missing
                    }
                    _ => NotKept::Refused(error.to_string()),
                });
            }
        };
        let directory = parent.join(organization.as_str());
        owner_only(&directory)?;
        Ok(directory)
    }

    /// Makes the directory of a new organization, under an id nobody gave
    /// before: 128 bits of the operating system's randomness, as the store
    /// gives its own ids.
    pub(crate) fn make_new(&self) -> Result<(OrgId, PathBuf), ControlPlaneError> {
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes).map_err(|error| {
            ControlPlaneError::Message(format!("random generation failed: {error}"))
        })?;
        let digits: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let organization =
            OrgId::new(format!("org-{digits}")).expect("letters, digits and a hyphen are an id");
        let directory = self.make(&organization)?;
        Ok((organization, directory))
    }

    /// Makes the directory of `organization`. An id that was ever made here
    /// is never made again: the directory must not exist.
    pub(super) fn make(&self, organization: &OrgId) -> Result<PathBuf, ControlPlaneError> {
        if !minted(organization) {
            return Err(ControlPlaneError::Message(format!(
                "{organization} is not an id this host makes"
            )));
        }
        let mut parent = self.dure_home.clone();
        for name in DIRECTORIES {
            parent = ensure_owner_subdirectory(&parent, name)?;
        }
        let directory = parent.join(organization.as_str());
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        assert_owner_directory(&directory)?;
        Ok(directory)
    }
}

impl TeamHome {
    /// Records which request asked for the organization in `directory`.
    pub(crate) fn record_created(
        &self,
        directory: &Path,
        created: &Created,
    ) -> Result<(), ControlPlaneError> {
        let bytes = serde_json::to_vec(created)
            .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
        private_record::write_bytes(&directory.join(CREATED), &bytes)
    }

    /// Which request asked for the organization in `directory`, if that was
    /// recorded and reads.
    pub(crate) fn created(&self, directory: &Path) -> Option<Created> {
        let bytes = private_record::read(&directory.join(CREATED)).ok()??;
        serde_json::from_slice(&bytes).ok()
    }

    /// Removes an organization's directory, store and all. A directory that
    /// is refused (a link, or open to others) is left as it is.
    ///
    /// It is first renamed to a tombstone, in one step, and that is made to
    /// last before anything in it goes: removing files one by one could stop
    /// with the store still there and its request record gone, and the
    /// organization would open again.
    pub(crate) fn remove(&self, organization: &OrgId) -> Result<(), ControlPlaneError> {
        let directory = self.directory_of(organization).map_err(|not_kept| {
            ControlPlaneError::Message(match not_kept {
                NotKept::Missing => format!("{organization} is not hosted here"),
                NotKept::Refused(why) => why,
            })
        })?;
        let tombstone = self.retire(&directory, organization)?;
        fs::remove_dir_all(tombstone)?;
        Ok(())
    }

    /// Renames an organization's directory to a tombstone, and syncs the
    /// directory that holds it so the rename outlasts a crash.
    pub(super) fn retire(
        &self,
        directory: &Path,
        organization: &OrgId,
    ) -> Result<PathBuf, ControlPlaneError> {
        let parent = directory
            .parent()
            .ok_or_else(|| ControlPlaneError::Message("an organization has a parent".into()))?;
        let mut bytes = [0_u8; 8];
        getrandom::fill(&mut bytes).map_err(|error| {
            ControlPlaneError::Message(format!("random generation failed: {error}"))
        })?;
        let digits: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let tombstone = parent.join(format!("{TOMBSTONE}{organization}-{digits}"));
        fs::rename(directory, &tombstone)?;
        fs::File::open(parent)?.sync_all()?;
        Ok(tombstone)
    }

    /// Takes away what deletes that stopped half way left: every tombstone,
    /// never following a link. What cannot be removed now is tried again
    /// next time.
    pub(crate) fn sweep_tombstones(&self) {
        let Ok(Some(parent)) = self.parent() else {
            return;
        };
        let Ok(entries) = fs::read_dir(&parent) else {
            return;
        };
        for entry in entries.flatten() {
            let named = entry.file_name();
            if !named
                .to_str()
                .is_some_and(|name| name.starts_with(TOMBSTONE))
            {
                continue;
            }
            let path = entry.path();
            let directory = fs::symlink_metadata(&path).is_ok_and(|kind| kind.is_dir());
            let removed = if directory {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            };
            if let Err(error) = removed {
                eprintln!("[team-host] Could not remove {}: {error}", path.display());
            }
        }
    }

    /// Adds a row to the home audit. Each row is written whole and synced
    /// before the operation answers.
    pub(crate) fn audit(&self, row: &Audited) -> Result<(), ControlPlaneError> {
        let parent = ensure_owner_subdirectory(&self.dure_home, DIRECTORIES[0])?;
        let mut line = serde_json::to_vec(row)
            .map_err(|error| ControlPlaneError::Message(error.to_string()))?;
        line.push(b'\n');
        let mut file = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(parent.join(HOME_AUDIT))?;
        file.write_all(&line)?;
        file.sync_data()?;
        Ok(())
    }
}

/// Whether `directory` is there, a directory and no link, and its owner's
/// alone.
fn owner_only(directory: &Path) -> Result<(), NotKept> {
    match assert_owner_directory(directory) {
        Ok(()) => Ok(()),
        Err(ControlPlaneError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            Err(NotKept::Missing)
        }
        Err(ControlPlaneError::Invalid(_)) => Err(NotKept::Refused(format!(
            "{} is a link, not a directory, or open to others",
            directory.display()
        ))),
        Err(error) => Err(NotKept::Refused(error.to_string())),
    }
}
