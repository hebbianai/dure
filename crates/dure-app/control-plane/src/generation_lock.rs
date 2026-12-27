//! `service.<generation>.lock` in the backend root. The process that serves a
//! generation holds its lock for as long as it runs, and the kernel lets go of
//! it when that process ends, however it ends. A lock that no process holds
//! therefore proves that no process serves that generation.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
use crate::held_process::LocalFileIdentity;

use crate::{ControlPlaneError, ensure_backend_root, owner_file, valid_generation};

const STOPPED_POLL: Duration = Duration::from_millis(40);

fn lock_path(root: &Path, generation: &str) -> PathBuf {
    root.join(format!("service.{generation}.lock"))
}

/// flock conflicts between open file descriptions, so this fails while any
/// other open of the file, in this process or another, holds it.
fn try_lock(lock: &File) -> Result<(), ControlPlaneError> {
    fs2::FileExt::try_lock_exclusive(lock).map_err(|_| ControlPlaneError::GenerationRunning)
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
    // For writing too, which a lock of one's own needs on NFS.
    let path = lock_path(root, generation);
    #[cfg(unix)]
    let opened = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(&path)
    };
    #[cfg(windows)]
    let opened = hmux_local_platform::private_storage::open_existing_lock_file(&path)
        .map_err(io::Error::from);
    let lock = match opened {
        Ok(lock) => lock,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    #[cfg(windows)]
    if !crate::private_record::private_file(&dure_private_files::Entry::of(&lock)?) {
        return Err(ControlPlaneError::Invalid(
            "The generation lock must be a private file.",
        ));
    }
    try_lock(&lock)?;
    Ok(Some(lock))
}

/// The lock file itself, which only the process that serves `generation`
/// keeps open.
// Hmux exposes this proof of a process holding an open descriptor only on Unix.
#[cfg(unix)]
pub(crate) fn file(root: &Path, generation: &str) -> io::Result<LocalFileIdentity> {
    LocalFileIdentity::at(&lock_path(root, generation))
}

/// Windows can identify the lock. Proving that a particular process
/// holds it is a separate operation, currently Unix-only in Hmux.
#[cfg(windows)]
pub(crate) fn file(root: &Path, generation: &str) -> io::Result<dure_private_files::FileId> {
    let entry = dure_private_files::Entry::at(&lock_path(root, generation))?;
    if !crate::private_record::private_file(&entry) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(entry.id())
}

/// Whether a process that holds its lock ever served `generation`. One from
/// before the locks left none.
pub(crate) fn exists(root: &Path, generation: &str) -> bool {
    fs::symlink_metadata(lock_path(root, generation)).is_ok()
}

/// Whether no process serves `generation`.
pub(crate) fn released(root: &Path, generation: &str) -> bool {
    hold_stopped(root, generation).is_ok()
}

/// What `dure-control-plane await-generation-stopped` waits for.
#[derive(Clone, Debug)]
pub struct AwaitGenerationStoppedOptions {
    pub home: PathBuf,
    pub generation: String,
    pub timeout: Duration,
}

/// Returns once no process serves the generation: the proof that a process
/// told to stop has ended, whether or not it still answers. A process that
/// acknowledged the stop and then hung still holds the lock, so a successor
/// never takes over beside it (#1995). `GenerationRunning` when a process
/// still serves it at the deadline.
pub fn await_generation_stopped(
    options: AwaitGenerationStoppedOptions,
) -> Result<(), ControlPlaneError> {
    let backend_root = ensure_backend_root(&options.home)?;
    let deadline = Instant::now() + options.timeout;
    loop {
        match hold_stopped(backend_root.durable(), &options.generation) {
            Ok(_) => return Ok(()),
            Err(ControlPlaneError::GenerationRunning) if Instant::now() < deadline => {
                thread::sleep(STOPPED_POLL);
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GENERATION: &str = "local-v1-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    /// What `attempt` gives once no process holds the lock the test dropped.
    /// The tests beside this one start processes, and between its fork and
    /// its exec such a child holds a copy of every file open here, this lock's
    /// included.
    fn once_let_go<T>(mut attempt: impl FnMut() -> Result<T, ControlPlaneError>) -> T {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match attempt() {
                Err(ControlPlaneError::GenerationRunning) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(1));
                }
                result => return result.unwrap(),
            }
        }
    }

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
        let held = once_let_go(|| hold_stopped(root.path(), GENERATION));
        assert!(held.is_some());
        assert!(matches!(
            acquire(root.path(), GENERATION),
            Err(ControlPlaneError::GenerationRunning)
        ));
        drop(held);
        drop(once_let_go(|| acquire(root.path(), GENERATION)));
        once_let_go(|| match released(root.path(), GENERATION) {
            true => Ok(()),
            false => Err(ControlPlaneError::GenerationRunning),
        });
    }

    #[test]
    fn awaiting_a_stop_returns_once_the_serving_process_lets_go() {
        let home = tempfile::tempdir().unwrap();
        let root = ensure_backend_root(home.path())
            .unwrap()
            .durable()
            .to_path_buf();
        let options = |timeout| AwaitGenerationStoppedOptions {
            home: home.path().into(),
            generation: GENERATION.into(),
            timeout,
        };
        await_generation_stopped(options(Duration::ZERO)).unwrap();

        let serving = acquire(&root, GENERATION).unwrap();
        let started = Instant::now();
        assert!(matches!(
            await_generation_stopped(options(Duration::from_millis(200))),
            Err(ControlPlaneError::GenerationRunning)
        ));
        assert!(started.elapsed() >= Duration::from_millis(200));

        let stopping = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            drop(serving);
        });
        await_generation_stopped(options(Duration::from_secs(10))).unwrap();
        stopping.join().unwrap();
    }

    #[test]
    fn an_invalid_generation_is_never_released() {
        let root = tempfile::tempdir().unwrap();
        assert!(!released(root.path(), "../service"));
    }
}
