//! The removal on Windows, by path. Only this account can change what is in a
//! private folder; the folder itself could be swapped by whoever may write its
//! parent, which is the account's own temporary folder.

use std::path::Path;
use std::time::SystemTime;

use super::LeftFolders;
use crate::Entry;

impl LeftFolders<'_> {
    pub(super) fn remove_changed_before(&self, parent: &Path, changed_before: SystemTime) -> usize {
        let Ok(entries) = std::fs::read_dir(parent) else {
            return 0;
        };
        entries
            .flatten()
            .filter(|entry| self.is_named(entry.file_name().as_encoded_bytes()))
            .filter(|entry| self.remove(&entry.path(), changed_before).is_some())
            .count()
    }

    fn remove(&self, folder: &Path, changed_before: SystemTime) -> Option<()> {
        let entry = Entry::at(folder).ok()?;
        let metadata = entry.metadata();
        // A copy keeps the time of its last write, but not when it was made.
        let changed = metadata.modified().ok()?.max(metadata.created().ok()?);
        if entry.is_link() || !metadata.is_dir() || !entry.owner_only() || changed >= changed_before
        {
            return None;
        }
        let mut files = Vec::new();
        for file in std::fs::read_dir(folder).ok()? {
            let file = file.ok()?;
            let kind = file.file_type().ok()?;
            let writers = self
                .files
                .iter()
                .any(|known| file.file_name() == std::ffi::OsStr::new(known));
            // A link stays, and its folder with it.
            if !writers || !kind.is_file() {
                return None;
            }
            files.push(file.path());
        }
        for file in &files {
            std::fs::remove_file(file).ok()?;
        }
        std::fs::remove_dir(folder).ok()
    }
}
