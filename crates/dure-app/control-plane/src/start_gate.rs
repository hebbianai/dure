//! `backend.start.lock` in the backend root: no backend starts or is switched
//! to while an older one is being ended (#1995). A backend holds it shared
//! from before it opens the store until it has published itself, and so does a
//! staged activation around its switch; ending an older backend holds it
//! alone, from its last checks until that backend's process is gone.
//!
//! It is not `descriptor.transition.lock`: the backend that hung may hold that
//! one itself, and waiting for it here would never end.

use std::fs::File;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::{ControlPlaneError, owner_file};

const POLL: Duration = Duration::from_millis(40);

fn try_lock(
    root: &Path,
    operation: fn(&File) -> std::io::Result<()>,
) -> Result<Option<File>, ControlPlaneError> {
    let lock = owner_file(&root.join("backend.start.lock"))?;
    match operation(&lock) {
        Ok(()) => Ok(Some(lock)),
        Err(error) if crate::private_record::lock_contended(&error) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Held while a backend starts or is switched to. Refused at once while an
/// older backend is being ended: the launcher tries again.
pub(crate) fn start(root: &Path) -> Result<File, ControlPlaneError> {
    try_lock(root, fs2::FileExt::try_lock_shared)?.ok_or(ControlPlaneError::Invalid(
        "an older backend is being ended",
    ))
}

/// Whether an older backend is being ended now.
pub(crate) fn is_closed(root: &Path) -> bool {
    // Only an end holds it alone, so a start could share it otherwise.
    matches!(try_lock(root, fs2::FileExt::try_lock_shared), Ok(None))
}

/// What closing it came to.
pub(crate) enum Closing {
    /// Nothing starts until this is dropped.
    Closed(File),
    /// A backend still starts.
    Starting,
    /// Another command ends an older backend.
    Ending,
}

/// Held while an older backend is ended. Waits up to `timeout` for starts
/// under way, and not at all for another end.
pub(crate) async fn close(root: &Path, timeout: Duration) -> Result<Closing, ControlPlaneError> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(gate) = try_lock(root, fs2::FileExt::try_lock_exclusive)? {
            return Ok(Closing::Closed(gate));
        }
        if is_closed(root) {
            return Ok(Closing::Ending);
        }
        if Instant::now() >= deadline {
            return Ok(Closing::Starting);
        }
        tokio::time::sleep(POLL).await;
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn nothing_starts_while_an_older_backend_is_ended_and_it_waits_for_starts() {
        let root = tempfile::tempdir().unwrap();
        let (first, second) = (start(root.path()).unwrap(), start(root.path()).unwrap());
        let none = Duration::ZERO;
        let refused = async |timeout| match close(root.path(), timeout).await.unwrap() {
            Closing::Closed(_) => panic!("it closed"),
            refused => refused,
        };
        assert!(matches!(refused(none).await, Closing::Starting));
        assert!(!is_closed(root.path()));
        drop(first);
        assert!(matches!(refused(none).await, Closing::Starting));
        drop(second);

        // A test that starts a process now holds the lock on for a moment.
        let a_moment = Duration::from_secs(10);
        let closed = close(root.path(), a_moment).await.unwrap();
        assert!(matches!(closed, Closing::Closed(_)));
        assert!(is_closed(root.path()));
        assert!(start(root.path()).is_err());
        // Another end is told so at once, however long it would wait.
        let began = Instant::now();
        assert!(matches!(refused(a_moment).await, Closing::Ending));
        assert!(began.elapsed() < a_moment);
        drop(closed);
        let deadline = Instant::now() + a_moment;
        while !matches!(close(root.path(), none).await.unwrap(), Closing::Closed(_)) {
            assert!(Instant::now() < deadline, "it could never be closed again");
            tokio::time::sleep(POLL).await;
        }
        let deadline = Instant::now() + a_moment;
        while start(root.path()).is_err() {
            assert!(Instant::now() < deadline, "no backend may start again");
            tokio::time::sleep(POLL).await;
        }
    }
}
