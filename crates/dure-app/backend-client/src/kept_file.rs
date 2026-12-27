//! What tells a file only this account can open from another one, or from what
//! it was before: for files that are read once and acted on later.

use dure_private_files::{Entry, FileId};

/// One state of one file. All but `id` are the numbers Node gives for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileState {
    /// What tells it from every other file. On Windows `device` and `inode`
    /// are too short for that.
    pub(crate) id: FileId,
    pub device: u64,
    pub inode: u64,
    pub size: u64,
    pub modified_seconds: i64,
    pub modified_nanoseconds: i64,
    /// When its content, name or access last changed.
    pub changed_seconds: i64,
    pub changed_nanoseconds: i64,
}

impl FileState {
    #[must_use]
    pub fn of(entry: &Entry) -> Self {
        let (device, inode) = entry.node_id();
        let (modified_seconds, modified_nanoseconds) = entry.written();
        let (changed_seconds, changed_nanoseconds) = entry.changed();
        Self {
            id: entry.id(),
            device,
            inode,
            size: entry.metadata().len(),
            modified_seconds,
            modified_nanoseconds,
            changed_seconds,
            changed_nanoseconds,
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
