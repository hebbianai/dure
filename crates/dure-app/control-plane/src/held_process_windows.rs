//! Another process on Windows. Dure can't hold on to one there yet, nor tell
//! its parent for certain, so whoever asks is refused: a backend that doesn't
//! answer is never ended, and no terminal is told a secret.

use std::convert::Infallible;
use std::io;
use std::path::Path;

use dure_backend_client::FileState;
use dure_private_files::Entry;
use hmux_client::ProcessDescriptor;

fn unsupported<T>() -> io::Result<T> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Dure can't check another program on Windows yet",
    ))
}

// Their usual numbers, which nothing here is ever sent.
pub(crate) const SIGKILL: i32 = 9;
pub(crate) const SIGTERM: i32 = 15;

/// A file, wherever it is named.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LocalFileIdentity {
    pub device: u64,
    pub inode: u64,
}

impl LocalFileIdentity {
    /// The file at `path` now, following links.
    pub(crate) fn at(path: &Path) -> io::Result<Self> {
        let state = FileState::of(&Entry::behind(path)?);
        Ok(Self {
            device: state.device,
            inode: state.inode,
        })
    }
}

pub(crate) struct LocalProcessOwner {
    pub real_user: u32,
    pub effective_user: u32,
}

/// Never made: [`Self::hold`] refuses.
pub(crate) struct HeldLocalProcess(Infallible);

impl HeldLocalProcess {
    pub(crate) fn hold(_process_id: u32) -> io::Result<Self> {
        unsupported()
    }

    pub(crate) fn process_id(&self) -> u32 {
        match self.0 {}
    }

    pub(crate) fn start_marker(&self) -> &str {
        match self.0 {}
    }

    pub(crate) fn is_current(&self) -> io::Result<bool> {
        match self.0 {}
    }

    pub(crate) fn started_at_unix_ms(&self) -> io::Result<u64> {
        match self.0 {}
    }

    pub(crate) fn owner(&self) -> io::Result<LocalProcessOwner> {
        match self.0 {}
    }

    pub(crate) fn executable(&self) -> io::Result<LocalFileIdentity> {
        match self.0 {}
    }

    pub(crate) fn has_open(&self, _file: LocalFileIdentity) -> io::Result<bool> {
        match self.0 {}
    }

    pub(crate) fn listens_at(&self, _path: &Path) -> io::Result<bool> {
        match self.0 {}
    }

    pub(crate) fn signal(&self, _signal: i32) -> io::Result<bool> {
        match self.0 {}
    }
}

pub(crate) fn parent_of(_process: &ProcessDescriptor) -> io::Result<Option<ProcessDescriptor>> {
    unsupported()
}

/// Windows has no user numbers, and nothing here compares one.
pub(crate) fn user() -> u32 {
    0
}
