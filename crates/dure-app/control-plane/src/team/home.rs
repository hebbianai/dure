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

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use dure_team::id::OrgId;

use crate::{ControlPlaneError, assert_owner_directory, ensure_owner_subdirectory};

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

impl TeamHome {
    pub(crate) fn in_dure_home(dure_home: &Path) -> Self {
        Self {
            dure_home: dure_home.to_path_buf(),
        }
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
            if let Some(organization) = name.to_str().and_then(|name| OrgId::new(name).ok()) {
                kept.push(organization);
            }
        }
        kept.sort();
        Ok(kept)
    }

    /// The directory of `organization`, once it is known to be one this host
    /// may open.
    pub(crate) fn directory_of(&self, organization: &OrgId) -> Result<PathBuf, NotKept> {
        let parent = self
            .parent()
            .map_err(|error| NotKept::Refused(error.to_string()))?
            .ok_or(NotKept::Missing)?;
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
