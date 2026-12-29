//! The execution lease on Windows: a file in its folder that is open for one
//! process alone. While it is open nobody can move or delete the folder.
//!
//! Git doesn't inherit it. Each Git command of Dure runs in a Job that ends all
//! its processes when the command is over, and waits for that. Where this
//! process is ended from outside, Windows ends them with it, a moment later.

use super::*;
use crate::git_process::{GIT_TIMEOUT, capture_git_output};
use std::fs::{File, OpenOptions};
use std::marker::PhantomData;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const FILE: &str = "lease";
const ERROR_SHARING_VIOLATION: i32 = 32;
const FILE_SHARE_DELETE: u32 = 4;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// Says that the lease is held. A command needs nothing more from it.
pub struct ExecutionAnchor<'a>(PhantomData<&'a ExecutionLease>);

pub(super) struct ExecutionLease {
    file: File,
    directory: PathBuf,
}

impl ExecutionLease {
    pub(super) fn acquire(authority: &Authority) -> Result<Self, GitCheckoutUseError> {
        Self::hold(lease_directory(authority), GIT_TIMEOUT)
    }

    fn hold(directory: PathBuf, wait: Duration) -> Result<Self, GitCheckoutUseError> {
        Self::open(directory, wait, 0)
    }

    fn open(directory: PathBuf, wait: Duration, share: u32) -> Result<Self, GitCheckoutUseError> {
        let deadline = Instant::now() + wait;
        let file = loop {
            let opened = fs::create_dir_all(&directory).and_then(|()| {
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .share_mode(share)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                    .open(directory.join(FILE))
            });
            match opened {
                Ok(file) => break file,
                // A retiring lease can disappear or be delete-pending between
                // creating the folder and opening its file.
                Err(error)
                    if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION)
                        || error.kind() == std::io::ErrorKind::PermissionDenied
                        || lease_path_changed(&directory, &error) =>
                {
                    if Instant::now() >= deadline {
                        return Err(reconciliation_required(
                            "original Git execution still owns its lease",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(execution_error(error)),
            }
        };
        if !file.metadata().map_err(execution_error)?.is_file() {
            return Err(reconciliation_required(
                "creation execution lease is a link",
            ));
        }
        Ok(Self { file, directory })
    }

    pub(super) fn retire(authority: &Authority) {
        let directory = lease_directory(authority);
        // Still deny every reader and writer. Allow deletion through our
        // own handle's sharing mode only for this final, locked check.
        let Ok(lease) = Self::open(directory.clone(), GIT_TIMEOUT, FILE_SHARE_DELETE) else {
            return;
        };
        if still_removed(authority) && lease.file.metadata().is_ok_and(|file| file.len() == 0) {
            let _ = fs::remove_file(directory.join(FILE));
            drop(lease);
            // A successor that opened its file first keeps the folder nonempty.
            let _ = fs::remove_dir(directory);
        }
    }

    /// Every Git command of this lease has returned, and its Job with it.
    #[expect(clippy::unnecessary_wraps, reason = "on Unix it can fail")]
    pub(super) fn quiesce(self) -> Result<Self, GitCheckoutUseError> {
        Ok(self)
    }

    #[expect(clippy::unnecessary_wraps, reason = "on Unix it can fail")]
    pub(super) fn anchor(&self) -> Result<ExecutionAnchor<'_>, GitCheckoutUseError> {
        Ok(ExecutionAnchor(PhantomData))
    }

    /// The volume and the file of its folder.
    pub(super) fn directory_id(&self) -> Result<(String, String), GitCheckoutUseError> {
        let entry = dure_private_files::Entry::at(&self.directory).map_err(execution_error)?;
        let id = entry.id();
        Ok((id.volume.to_string(), id.file.to_string()))
    }

    pub(super) fn run_git(
        &self,
        repository: &Path,
        args: &[&str],
    ) -> Result<Output, GitCheckoutInstanceError> {
        capture_git_output(repository, args, None, GIT_TIMEOUT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_lease_at_a_time_and_its_folder_stays_where_it_is() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("one");
        fs::create_dir(&directory).unwrap();
        let hold = |wait| ExecutionLease::hold(directory.clone(), Duration::from_millis(wait));
        let first = hold(0).unwrap();
        let id = first.directory_id().unwrap();
        assert_eq!(
            hold(50).err().unwrap().code,
            "checkout_use_creation_reconcile_required"
        );
        assert!(fs::rename(&directory, root.path().join("moved")).is_err());
        let waiting = std::thread::scope(|scope| {
            let waiting = scope.spawn(|| hold(5_000));
            std::thread::sleep(Duration::from_millis(50));
            drop(first);
            waiting.join().unwrap().unwrap()
        });
        assert_eq!(waiting.directory_id().unwrap(), id);
    }

    #[test]
    fn a_link_in_its_place_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        fs::write(&target, "").unwrap();
        std::os::windows::fs::symlink_file(&target, root.path().join(FILE)).unwrap();
        assert!(ExecutionLease::hold(root.path().into(), Duration::ZERO).is_err());
    }
}
