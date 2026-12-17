//! `service.<generation>.lock` in the backend root. The process that serves a
//! generation holds its lock for as long as it runs, and the kernel lets go of
//! it when that process ends, however it ends. A lock that no process holds
//! therefore proves that no process serves that generation.

use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::{ControlPlaneError, owner_file, valid_generation};

fn lock_path(root: &Path, generation: &str) -> PathBuf {
    root.join(format!("service.{generation}.lock"))
}

/// flock conflicts between open file descriptions, so this fails while any
/// other open of the file, in this process or another, holds it.
fn try_lock(lock: &File) -> Result<(), ControlPlaneError> {
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        Ok(())
    } else {
        Err(ControlPlaneError::GenerationRunning)
    }
}

/// Takes `generation` for this process until the returned file is dropped;
/// `GenerationRunning` while another process serves it.
pub(crate) fn acquire(root: &Path, generation: &str) -> Result<File, ControlPlaneError> {
    let lock = owner_file(&lock_path(root, generation))?;
    try_lock(&lock)?;
    Ok(lock)
}

/// Holds `generation` while no process serves it, which proves that it
/// stopped and keeps it from starting again until the returned file is
/// dropped; `GenerationRunning` while a process still serves it. A generation
/// that never ran has no lock file, and nothing to hold.
pub(crate) fn hold_stopped(
    root: &Path,
    generation: &str,
) -> Result<Option<File>, ControlPlaneError> {
    if !valid_generation(generation) {
        return Err(ControlPlaneError::Invalid("generation is invalid"));
    }
    let lock = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(lock_path(root, generation))
    {
        Ok(lock) => lock,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    try_lock(&lock)?;
    Ok(Some(lock))
}

/// Whether no process serves `generation`.
pub(crate) fn released(root: &Path, generation: &str) -> bool {
    hold_stopped(root, generation).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GENERATION: &str = "local-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn a_generation_is_released_only_while_no_process_holds_it() {
        let root = tempfile::tempdir().unwrap();
        assert!(released(root.path(), GENERATION));
        assert!(hold_stopped(root.path(), GENERATION).unwrap().is_none());

        let serving = acquire(root.path(), GENERATION).unwrap();
        assert!(!released(root.path(), GENERATION));
        assert!(matches!(
            hold_stopped(root.path(), GENERATION),
            Err(ControlPlaneError::GenerationRunning)
        ));
        assert!(matches!(
            acquire(root.path(), GENERATION),
            Err(ControlPlaneError::GenerationRunning)
        ));

        drop(serving);
        let held = hold_stopped(root.path(), GENERATION).unwrap();
        assert!(held.is_some());
        assert!(matches!(
            acquire(root.path(), GENERATION),
            Err(ControlPlaneError::GenerationRunning)
        ));
        drop(held);
        assert!(released(root.path(), GENERATION));
        drop(acquire(root.path(), GENERATION).unwrap());
    }

    #[test]
    fn an_invalid_generation_is_never_released() {
        let root = tempfile::tempdir().unwrap();
        assert!(!released(root.path(), "../service"));
    }
}
