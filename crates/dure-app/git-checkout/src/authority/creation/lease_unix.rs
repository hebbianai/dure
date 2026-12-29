//! The execution lease on Unix: a lock on its folder, which Git inherits.

use super::*;
use crate::git_process::{GIT_TIMEOUT, capture_bound_git_output};
use fs2::FileExt;
use hebbian_bounded_process::UnixDirectoryAnchor;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The lease's folder, which a command keeps open and checks before it starts.
pub type ExecutionAnchor<'a> = UnixDirectoryAnchor<'a>;

pub(super) struct ExecutionLease {
    directory: File,
    path: PathBuf,
}

impl ExecutionLease {
    pub(super) fn acquire(authority: &Authority) -> Result<Self, GitCheckoutUseError> {
        let path = lease_directory(authority);
        let deadline = Instant::now() + GIT_TIMEOUT;
        loop {
            let result = DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&path)
                .and_then(|()| Self::open(&path))
                .and_then(|directory| Self::lock(directory, path.clone()));
            match result {
                // Retirement can remove either directory between mkdir, open and flock.
                Err(error) if lease_path_changed(&path, &error) && Instant::now() < deadline => {
                    continue;
                }
                result => return result.map_err(lock_error),
            }
        }
    }

    fn open(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
    }

    fn lock(directory: File, path: PathBuf) -> io::Result<Self> {
        let deadline = Instant::now() + GIT_TIMEOUT;
        loop {
            match FileExt::try_lock_exclusive(&directory) {
                Ok(()) => break,
                Err(error)
                    if error.kind() == ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(error),
            }
        }
        // An open descriptor survives rmdir. Only the inode still named by
        // the path after we win flock can exclude a new creator.
        let held = directory.metadata()?;
        let named = fs::symlink_metadata(&path)?;
        if (held.dev(), held.ino()) != (named.dev(), named.ino()) {
            return Err(ErrorKind::NotFound.into());
        }
        Ok(Self { directory, path })
    }

    pub(super) fn retire(authority: &Authority) {
        let path = lease_directory(authority);
        let Ok(directory) = Self::open(&path) else {
            return;
        };
        if let Ok(lease) = Self::lock(directory, path)
            && still_removed(authority)
        {
            // Keep flock until the name is gone. Waiters must reopen it.
            let _ = fs::remove_dir(&lease.path);
        }
    }

    pub(super) fn quiesce(self) -> Result<Self, GitCheckoutUseError> {
        // A second open description must acquire the same inode after the
        // parent's original handle closes. A duplicated handle would keep the
        // old lock, proving nothing about surviving Git children.
        let directory = Self::open(&self.path).map_err(lock_error)?;
        let original = self.directory.metadata().map_err(execution_error)?;
        let reopened = directory.metadata().map_err(execution_error)?;
        if (original.dev(), original.ino()) != (reopened.dev(), reopened.ino()) {
            return Err(reconciliation_required(
                "creation execution lease was replaced",
            ));
        }
        let path = self.path.clone();
        drop(self);
        Self::lock(directory, path).map_err(lock_error)
    }

    pub(super) fn anchor(&self) -> Result<ExecutionAnchor<'_>, GitCheckoutUseError> {
        UnixDirectoryAnchor::new(self.directory.as_fd(), &self.path).map_err(|cause| {
            reconciliation_required(&format!("creation execution anchor: {cause:?}"))
        })
    }

    /// The device and the file of its folder.
    pub(super) fn directory_id(&self) -> Result<(String, String), GitCheckoutUseError> {
        let metadata = self.directory.metadata().map_err(execution_error)?;
        Ok((metadata.dev().to_string(), metadata.ino().to_string()))
    }

    /// Runs Git so that it holds the lease as long as any process of it lives.
    pub(super) fn run_git(
        &self,
        repository: &Path,
        args: &[&str],
    ) -> Result<Output, GitCheckoutInstanceError> {
        let anchor = self.anchor().map_err(|error| {
            GitCheckoutInstanceError::new("worktree_git_unavailable", error.message)
        })?;
        capture_bound_git_output(repository, args, std::slice::from_ref(&anchor))
    }
}

fn lock_error(error: io::Error) -> GitCheckoutUseError {
    match error.kind() {
        ErrorKind::WouldBlock => {
            reconciliation_required("original Git execution still owns its lease")
        }
        ErrorKind::NotFound => reconciliation_required("creation execution lease was replaced"),
        _ => execution_error(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dangling_lease_symlink_is_not_a_directory_removal_race() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("lease");
        std::os::unix::fs::symlink(root.path().join("missing"), &path).unwrap();
        let error = DirBuilder::new().recursive(true).create(&path).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        assert!(!lease_path_changed(&path, &error));
    }

    #[test]
    fn a_waiter_cannot_use_a_directory_opened_before_retirement() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("lease");
        fs::create_dir(&path).unwrap();
        let waiter = ExecutionLease::open(&path).unwrap();
        fs::remove_dir(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let _successor =
            ExecutionLease::lock(ExecutionLease::open(&path).unwrap(), path.clone()).unwrap();
        assert!(ExecutionLease::lock(waiter, path).is_err());
    }

    #[test]
    fn quiescence_waits_for_every_handle_of_the_original_open_description() {
        let root = tempfile::tempdir().unwrap();
        let path = fs::canonicalize(root.path()).unwrap();
        let lease =
            ExecutionLease::lock(ExecutionLease::open(&path).unwrap(), path.clone()).unwrap();
        let inheritor = lease.directory.try_clone().unwrap();
        let (entered, waiting) = std::sync::mpsc::channel();
        let (finished, completion) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            entered.send(()).unwrap();
            let lease = lease.quiesce().unwrap();
            finished.send(()).unwrap();
            lease
        });
        waiting.recv_timeout(Duration::from_secs(2)).unwrap();
        let early = completion.recv_timeout(Duration::from_millis(200));
        drop(inheritor);
        let recovered = worker.join().unwrap();
        assert_eq!(early, Err(std::sync::mpsc::RecvTimeoutError::Timeout));
        completion.recv_timeout(Duration::from_secs(2)).unwrap();
        let observer = ExecutionLease::open(&path).unwrap();
        assert_eq!(
            FileExt::try_lock_exclusive(&observer).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        drop(recovered);
        // Other concurrently running tests may briefly inherit CLOEXEC FDs
        // between fork and exec. Availability is eventual, not instantaneous.
        ExecutionLease::lock(observer, path).unwrap();
    }
}
