//! The execution lease on Unix: a lock on its folder, which Git inherits.

use super::*;
use crate::git_process::{GIT_TIMEOUT, capture_bound_git_output};
use fs2::FileExt;
use hebbian_bounded_process::UnixDirectoryAnchor;
use std::fs::{DirBuilder, File, OpenOptions};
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
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)
            .map_err(execution_error)?;
        Self::lock(Self::open(&path)?, path)
    }

    fn open(path: &Path) -> Result<File, GitCheckoutUseError> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
            .map_err(execution_error)
    }

    fn lock(directory: File, path: PathBuf) -> Result<Self, GitCheckoutUseError> {
        let deadline = Instant::now() + GIT_TIMEOUT;
        loop {
            match FileExt::try_lock_exclusive(&directory) {
                Ok(()) => break,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(reconciliation_required(
                            "original Git execution still owns its lease",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(execution_error(error)),
            }
        }
        Ok(Self { directory, path })
    }

    pub(super) fn quiesce(self) -> Result<Self, GitCheckoutUseError> {
        // A second open description must acquire the same inode after the
        // parent's original handle closes. A duplicated handle would keep the
        // old lock, proving nothing about surviving Git children.
        let directory = Self::open(&self.path)?;
        let original = self.directory.metadata().map_err(execution_error)?;
        let reopened = directory.metadata().map_err(execution_error)?;
        if (original.dev(), original.ino()) != (reopened.dev(), reopened.ino()) {
            return Err(reconciliation_required(
                "creation execution lease was replaced",
            ));
        }
        let path = self.path.clone();
        drop(self);
        Self::lock(directory, path)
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

#[cfg(test)]
mod tests {
    use super::*;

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
