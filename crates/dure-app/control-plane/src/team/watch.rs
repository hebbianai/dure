use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use dure_team::id::{DeviceId, OrgId};

/// Ends every connection a device has open, for an organization: given by
/// the hub's team link while it runs.
pub(crate) type Closer = Arc<dyn Fn(&OrgId, &DeviceId) + Send + Sync>;

/// What wakes one organization's watchers: how many times it stored
/// something, and a signal each time that rises.
#[derive(Debug, Default)]
pub(crate) struct Wake {
    stored: Mutex<u64>,
    rose: Condvar,
}

impl Wake {
    /// How many times the organization stored something so far.
    pub(crate) fn count(&self) -> u64 {
        *self.stored.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The organization stored something: whoever waits looks again.
    pub(crate) fn rise(&self) {
        let mut stored = self.stored.lock().unwrap_or_else(PoisonError::into_inner);
        *stored = stored.wrapping_add(1);
        self.rose.notify_all();
    }

    /// Waits until the count is no longer `seen`, or `wait` has passed.
    pub(crate) fn wait_past(&self, seen: u64, wait: Duration) {
        let stored = self.stored.lock().unwrap_or_else(PoisonError::into_inner);
        let waited = self
            .rose
            .wait_timeout_while(stored, wait, |count| *count == seen);
        drop(waited.unwrap_or_else(PoisonError::into_inner));
    }
}
