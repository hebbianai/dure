//! Which accounts started with the settings files they already had, because
//! Dure couldn't write them again, so that it is said once for each and again
//! only after a launch that could.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

static SAID: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn said() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    SAID.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether this is the first time since the account's files were written.
pub(super) fn first(account_directory: &Path) -> bool {
    said().insert(account_directory.to_path_buf())
}

pub(super) fn clear(account_directory: &Path) {
    said().remove(account_directory);
}
