//! The accounts that started with the settings files they already had, because
//! Dure couldn't write them again. Dure says so once for each account, and
//! again only after a launch that could write them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

static TOLD: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn told() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    TOLD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Says why, unless it was said since the account's last refresh. `reason`
/// names the step and the system's error, never a path or a setting.
pub(super) fn report(account_directory: &Path, provider: &str, reason: &str) -> bool {
    let first = told().insert(account_directory.to_path_buf());
    if first {
        eprintln!(
            "{provider} account started with the settings files it had; they could not be \
             written again: {reason}"
        );
    }
    first
}

pub(super) fn clear(account_directory: &Path) {
    told().remove(account_directory);
}
