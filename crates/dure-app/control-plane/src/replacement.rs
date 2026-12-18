//! Whether the replacement of a backend by another is settled (#1995). The CLI
//! keeps an intent for it on disk and drops it once the replaced backend is
//! gone. A CLI from before #2455 drops it once that one is silent, and one
//! that acknowledged the stop and then hung is silent too. So the replaced
//! backend's generation lock decides as well: while it is held, the
//! replacement is pending, whatever became of the intent.

use std::io;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use crate::generation_lock;

/// Whether the replacement of `source` has an intent, or one that can't be
/// looked for.
pub(crate) fn has_intent(root: &Path, source: &str) -> bool {
    !matches!(
        std::fs::symlink_metadata(
            root.join("replacement-intents")
                .join(format!("{source}.json")),
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    )
}

pub(crate) fn is_pending(root: &Path, source: &str) -> bool {
    !Replaced::default().is_settled(root, source)
}

/// What a backend knows of the one it replaced.
#[derive(Debug, Default)]
pub(crate) struct Replaced {
    /// Its process ended. That is asked until it did, and not again: a
    /// generation that was replaced is never served again.
    gone: Mutex<bool>,
}

impl Replaced {
    pub(crate) fn is_settled(&self, root: &Path, source: &str) -> bool {
        if has_intent(root, source) {
            return false;
        }
        // One at a time: looking holds the lock for a moment, which another
        // look would take for the process that served it.
        let mut gone = self.gone.lock().unwrap_or_else(PoisonError::into_inner);
        *gone = *gone || generation_lock::released(root, source);
        *gone
    }
}
