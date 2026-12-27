//! What tells a file only this account can open from another one, or from what
//! it was before: for files that are read once and acted on later.

use dure_private_files::Entry;

/// One state of one file, in the numbers Node gives for it: Dure's command
/// line compares them with its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileState {
    pub device: u64,
    pub inode: u64,
    pub size: u64,
    pub modified_seconds: i64,
    pub modified_nanoseconds: i64,
    /// When its content, name or access last changed. On Windows, where only
    /// the content's time is at hand, the same as `modified_*`.
    pub changed_seconds: i64,
    pub changed_nanoseconds: i64,
}

impl FileState {
    #[cfg(unix)]
    #[must_use]
    pub fn of(entry: &Entry) -> Self {
        use std::os::unix::fs::MetadataExt as _;
        let metadata = entry.metadata();
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            size: metadata.len(),
            modified_seconds: metadata.mtime(),
            modified_nanoseconds: metadata.mtime_nsec(),
            changed_seconds: metadata.ctime(),
            changed_nanoseconds: metadata.ctime_nsec(),
        }
    }

    #[cfg(windows)]
    #[must_use]
    pub fn of(entry: &Entry) -> Self {
        use std::os::windows::fs::MetadataExt as _;
        /// Windows counts in steps of 100 nanoseconds.
        const STEPS: u64 = 10_000_000;
        /// And from the year 1601 on.
        const SECONDS_TO_1970: i64 = 11_644_473_600;
        let (id, metadata) = (entry.id(), entry.metadata());
        let written = metadata.last_write_time();
        let seconds = (written / STEPS) as i64 - SECONDS_TO_1970;
        let nanoseconds = (written % STEPS * 100) as i64;
        Self {
            // The serial number Windows shows for a drive. Node knows no more.
            device: id.volume & u64::from(u32::MAX),
            // NTFS numbers its files in the lower half alone.
            inode: (id.file as u64) ^ ((id.file >> 64) as u64),
            size: metadata.len(),
            modified_seconds: seconds,
            modified_nanoseconds: nanoseconds,
            changed_seconds: seconds,
            changed_nanoseconds: nanoseconds,
        }
    }

    /// This, or the same content after the file lost one of its names.
    pub(crate) fn same_content(&self, later: &Self) -> bool {
        Self {
            changed_seconds: later.changed_seconds,
            changed_nanoseconds: later.changed_nanoseconds,
            ..*self
        } == *later
    }
}

/// A plain file, of this account alone, that holds something and no more than
/// `maximum` bytes.
pub(crate) fn owner_only_regular(entry: &Entry, maximum: u64) -> bool {
    let metadata = entry.metadata();
    metadata.is_file() && entry.owner_only() && metadata.len() > 0 && metadata.len() <= maximum
}
