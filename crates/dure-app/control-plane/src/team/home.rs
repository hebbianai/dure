//! Where the organizations this backend hosts are kept:
//! `<DURE_HOME>/team/<org-id>/`, one owner-only directory each, holding the
//! store's file.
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

const DIRECTORY: &str = "team";

/// The organizations kept in one `DURE_HOME`.
#[derive(Clone, Debug)]
pub(crate) struct TeamHome {
    dure_home: PathBuf,
}

/// An organization's directory, as found.
#[derive(Debug)]
pub(crate) struct Kept {
    pub(crate) organization: OrgId,
    /// Its directory, or why it cannot be one.
    pub(crate) directory: Result<PathBuf, String>,
}

impl TeamHome {
    pub(crate) fn in_dure_home(dure_home: &Path) -> Self {
        Self {
            dure_home: dure_home.to_path_buf(),
        }
    }

    fn directory(&self) -> PathBuf {
        self.dure_home.join(DIRECTORY)
    }

    /// The organizations kept here. An entry not named for an organization
    /// is none, and is left as it is. Reading makes nothing, and a home that
    /// is a link or that others can read is not read at all.
    pub(crate) fn kept(&self) -> Result<Vec<Kept>, ControlPlaneError> {
        let parent = self.directory();
        match assert_owner_directory(&parent) {
            Err(ControlPlaneError::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Vec::new());
            }
            checked => checked?,
        }
        let entries = fs::read_dir(parent)?;
        let mut kept = Vec::new();
        for entry in entries {
            let entry = entry?;
            let Some(organization) = entry
                .file_name()
                .to_str()
                .and_then(|name| OrgId::new(name).ok())
            else {
                continue;
            };
            let path = entry.path();
            let directory = assert_owner_directory(&path)
                .map(|()| path)
                .map_err(|error| error.to_string());
            kept.push(Kept {
                organization,
                directory,
            });
        }
        kept.sort_by(|one, other| one.organization.cmp(&other.organization));
        Ok(kept)
    }

    /// Makes the directory of a new organization. An id that was ever made
    /// here is never made again: the directory must not exist.
    pub(crate) fn make(&self, organization: &OrgId) -> Result<PathBuf, ControlPlaneError> {
        let parent = ensure_owner_subdirectory(&self.dure_home, DIRECTORY)?;
        let directory = parent.join(organization.as_str());
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        assert_owner_directory(&directory)?;
        Ok(directory)
    }
}
