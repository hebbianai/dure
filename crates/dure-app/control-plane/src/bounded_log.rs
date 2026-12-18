//! One small log file of the backend's, in `<backend>/logs`.
//!
//! At [`MAX_LOG_BYTES`] the file moves to one previous file, which it
//! replaces, so a log never holds more than twice that. Its directory and
//! files are the owner's only, as every backend file is.

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::{ControlPlaneError, ensure_owner_subdirectory, owner_append_file};

/// How large a log grows before it moves to its previous file.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;
pub(crate) const LOGS_DIRECTORY: &str = "logs";

pub(crate) struct BoundedLog {
    path: PathBuf,
    file: Option<File>,
    /// The file ends in the middle of a line whose write failed.
    torn: bool,
}

impl BoundedLog {
    /// The log `name` in `<backend_root>/logs`. Fails when that directory is
    /// not the owner's only.
    pub(crate) fn open(backend_root: &Path, name: &str) -> Result<Self, ControlPlaneError> {
        Ok(Self {
            path: ensure_owner_subdirectory(backend_root, LOGS_DIRECTORY)?.join(name),
            file: None,
            torn: false,
        })
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn previous_path(&self) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(".1");
        name.into()
    }

    /// Appends one line, which ends with its line break.
    pub(crate) fn append(&mut self, line: &[u8]) -> Result<(), ControlPlaneError> {
        // Another backend generation on this home may have moved the file
        // since: follow the path rather than the file.
        if self
            .file
            .as_ref()
            .is_some_and(|file| !is_the_file_at(file, &self.path))
        {
            self.file = None;
        }
        let written = match self.file.as_ref() {
            Some(file) => file.metadata()?.len(),
            None => fs::symlink_metadata(&self.path).map_or(0, |metadata| metadata.len()),
        };
        if written + line.len() as u64 > MAX_LOG_BYTES {
            self.file = None;
            match fs::rename(&self.path, self.previous_path()) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let file = match self.file.as_mut() {
            Some(file) => file,
            None => self.file.insert(owner_append_file(&self.path)?),
        };
        if self.torn {
            file.write_all(b"\n")?;
            self.torn = false;
        }
        let before = file.metadata()?.len();
        file.write_all(line).map_err(|error| {
            self.torn = file
                .metadata()
                .is_ok_and(|metadata| metadata.len() > before);
            error.into()
        })
    }
}

fn is_the_file_at(file: &File, path: &Path) -> bool {
    match (file.metadata(), fs::symlink_metadata(path)) {
        (Ok(open), Ok(named)) => open.dev() == named.dev() && open.ino() == named.ino(),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
