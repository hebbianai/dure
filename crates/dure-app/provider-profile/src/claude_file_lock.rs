//! Claude's own lock on a `.claude.json`, for whatever in Dure writes one.
//!
//! Claude Code makes the folder `.claude.json.lock` beside the file, reads the
//! file again, renames a new one over it and removes the folder. It touches the
//! folder every 5 s while it holds it, and takes one that nobody has touched
//! for 10 s as left behind: it removes that and makes its own (read in 2.1.112,
//! measured with 2.1.358). Dure never removes a lock another process made.
//!
//! `cli/lib/account-overlay-lock.mjs` takes the same lock for the CLI.
//! `testdata/claude-file-lock.json` holds both to one rule.

use crate::platform::claude_lock_folder;
use dure_private_files::Entry;
use std::fs::File;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use super::typed_error;

/// How long Claude leaves a lock alone that nobody touches.
const STALE: Duration = Duration::from_secs(10);
/// After this nobody holds a lock any more, and it isn't waited for: only a
/// Claude that saves in that account clears it, which can be never. A little
/// longer than Claude's own limit, so that one that waits too can do that.
pub(crate) const LEFT_BEHIND: Duration = Duration::from_secs(12);
/// A lock touched less than this ago is fresh enough.
const FRESH: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(10);

/// Held until it is dropped.
pub(crate) struct ClaudeFileLock {
    path: PathBuf,
    /// The folder this made. While it is open, no other gets its file ID.
    folder: Option<File>,
}

impl ClaudeFileLock {
    /// Takes the lock on `file`, at the latest at `deadline`. It is tried once
    /// also when that has passed.
    pub(crate) fn take(file: &Path, deadline: Instant) -> Result<Self, String> {
        let path = lock_path(file);
        let failed = |error: std::io::Error| {
            typed_error(
                "credential_shared_state_io",
                format!("Claude's lock can't be made: {error}"),
            )
        };
        loop {
            match std::fs::create_dir(&path) {
                Ok(()) => break,
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                // Windows can deny creation until the last handle to a
                // just-removed folder closes. Use the same bounded wait.
                #[cfg(windows)]
                Err(error) if error.kind() == ErrorKind::PermissionDenied => {}
                Err(error) => return Err(failed(error)),
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if let Some(error) = Self::left_behind(file) {
                return Err(error);
            }
            if left.is_zero() {
                return Err(typed_error(
                    "credential_shared_state_busy",
                    "Claude's settings are locked by another process",
                ));
            }
            std::thread::sleep(POLL.min(left));
        }
        let folder = claude_lock_folder(&path)
            .inspect_err(|_| {
                let _ = std::fs::remove_dir(&path);
            })
            .map_err(failed)?;
        Ok(Self {
            path,
            folder: Some(folder),
        })
    }

    /// Says so if a program that ended left a lock on `file` behind.
    pub(crate) fn left_behind(file: &Path) -> Option<String> {
        let path = lock_path(file);
        let touched = std::fs::symlink_metadata(&path)
            .and_then(|folder| folder.modified())
            .ok()?;
        (age(touched) >= LEFT_BEHIND).then(|| {
            typed_error(
                "credential_shared_state_busy",
                format!(
                    "a program that ended left Claude's lock behind. If no Claude is running, delete the folder {}, then try again",
                    path.display()
                ),
            )
        })
    }

    /// Whether the folder there is still the one this made. A Claude can have
    /// put its own there while this process was stopped, as by a sleep.
    fn is_ours(&self, folder: &File) -> bool {
        match (Entry::at(&self.path), Entry::of(folder)) {
            (Ok(there), Ok(made)) => !there.is_link() && there.id() == made.id(),
            _ => false,
        }
    }

    /// Keeps the lock from looking left behind, as Claude does. An error means
    /// that it did, and nothing may be written under it any more.
    pub(crate) fn refresh(&self) -> Result<(), String> {
        let lost = || {
            typed_error(
                "credential_shared_state_lock_lost",
                "Claude's lock was held too long",
            )
        };
        let folder = self.folder.as_ref().ok_or_else(lost)?;
        let touched = folder.metadata().and_then(|folder| folder.modified());
        let age = age(touched.map_err(|_| lost())?);
        if age >= STALE || !self.is_ours(folder) {
            return Err(lost());
        }
        if age >= FRESH {
            folder.set_modified(SystemTime::now()).map_err(|_| lost())?;
        }
        Ok(())
    }
}

impl Drop for ClaudeFileLock {
    fn drop(&mut self) {
        if let Some(folder) = self.folder.take()
            && self.is_ours(&folder)
        {
            #[cfg(windows)]
            drop(folder);
            // One that can't be removed goes stale, and Claude clears it.
            let _ = std::fs::remove_dir(&self.path);
        }
    }
}

fn age(touched: SystemTime) -> Duration {
    // Claude's own first touch lies up to a second ahead.
    touched.elapsed().unwrap_or_default()
}

fn lock_path(file: &Path) -> PathBuf {
    let mut path = file.as_os_str().to_owned();
    path.push(".lock");
    PathBuf::from(path)
}

#[cfg(test)]
#[path = "claude_file_lock_tests.rs"]
mod tests;
