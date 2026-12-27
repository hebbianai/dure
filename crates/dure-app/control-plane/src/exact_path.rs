//! Paths that count only when exactly what is expected stands there.

use std::path::{Path, PathBuf};

use dure_private_files::Entry;

/// The program at `path`, itself and no link: a plain file that may run and
/// that nobody but its owner and the system may change.
pub(crate) fn program(path: &Path) -> Option<Entry> {
    Entry::at(path).ok().filter(|entry| {
        path.is_absolute()
            && !entry.is_link()
            && entry.metadata().is_file()
            && crate::may_run(entry.metadata())
            && !entry.others_may_write()
    })
}

/// The real path of the folder at `path`, itself and no link, that is this
/// account's alone.
pub(crate) fn owner_directory(path: &Path) -> Option<PathBuf> {
    let entry = Entry::kept_at(path).ok()?;
    if !path.is_absolute() || entry.is_link() || !entry.metadata().is_dir() || !entry.owner_only() {
        return None;
    }
    dunce::canonicalize(path).ok()
}
