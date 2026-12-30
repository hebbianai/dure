//! One small log file of the backend's, in `<backend>/logs`.
//!
//! At [`MAX_LOG_BYTES`] the file moves to one previous file, which it
//! replaces, so a log never holds more than twice that. Its directory and
//! files are the owner's only, as every backend file is.

use dure_private_files::Entry;
use std::fs::{self, File};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};

use crate::{ControlPlaneError, ensure_owner_subdirectory, owner_append_file};

/// How large a log grows before it moves to its previous file.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;
pub const LOGS_DIRECTORY: &str = "logs";

pub struct BoundedLog {
    backend_root: PathBuf,
    path: PathBuf,
    file: Option<File>,
}

impl BoundedLog {
    /// The log `name` in `<backend_root>/logs`. Fails when that directory is
    /// not the owner's only.
    pub fn open(backend_root: &Path, name: &str) -> Result<Self, ControlPlaneError> {
        ensure_owner_subdirectory(backend_root, LOGS_DIRECTORY)?;
        Ok(Self::unopened(backend_root, name))
    }

    /// [`Self::open`], but it is each line that fails while that directory is
    /// not the owner's only.
    pub(crate) fn unopened(backend_root: &Path, name: &str) -> Self {
        Self {
            backend_root: backend_root.into(),
            path: backend_root.join(LOGS_DIRECTORY).join(name),
            file: None,
        }
    }

    #[cfg_attr(not(test), cfg(feature = "test-support"))]
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn previous_path(&self) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(".1");
        name.into()
    }

    /// The file a line goes to, opened unless it is.
    pub(crate) fn file(&mut self) -> Result<&mut File, ControlPlaneError> {
        self.let_go_if_moved();
        if self.file.is_none() {
            ensure_owner_subdirectory(&self.backend_root, LOGS_DIRECTORY)?;
            self.file = Some(owner_append_file(&self.path)?);
        }
        self.file
            .as_mut()
            .ok_or(ControlPlaneError::Invalid("backend log is not open"))
    }

    /// Another backend generation on this home may have moved the file since:
    /// follow the path rather than the file.
    fn let_go_if_moved(&mut self) {
        if self
            .file
            .as_ref()
            .is_some_and(|file| !is_the_file_at(file, &self.path))
        {
            self.file = None;
        }
    }

    /// Appends one line, which ends with its line break.
    pub fn append(&mut self, line: &[u8]) -> Result<(), ControlPlaneError> {
        self.let_go_if_moved();
        let written = match self.file.as_ref() {
            Some(file) => file.metadata()?.len(),
            None => fs::symlink_metadata(&self.path).map_or(0, |metadata| metadata.len()),
        };
        if written + line.len() as u64 > MAX_LOG_BYTES {
            self.file = None;
            ensure_owner_subdirectory(&self.backend_root, LOGS_DIRECTORY)?;
            match crate::private_record::replace(&self.path, &self.previous_path()) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let file = self.file()?;
        // A write that failed, of any backend on this home, can have left a
        // part of a line at the end.
        let mut last = *b"\n";
        let length = file.metadata()?.len();
        if length > 0 {
            #[cfg(windows)]
            if file.seek_read(&mut last, length - 1)? != 1 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            #[cfg(unix)]
            file.read_exact_at(&mut last, length - 1)?;
        }
        if &last != b"\n" {
            file.write_all(b"\n")?;
        }
        Ok(file.write_all(line)?)
    }
}

fn is_the_file_at(file: &File, path: &Path) -> bool {
    match (Entry::of(file), Entry::at(path)) {
        (Ok(open), Ok(named)) => {
            !named.is_link()
                && open.id() == named.id()
                && (cfg!(unix) || crate::private_record::private_file(&named))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
