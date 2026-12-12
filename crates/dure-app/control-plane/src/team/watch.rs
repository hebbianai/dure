//! What a member's watch of an organization needs beside the core's rules
//! (#1405 point 11, D0 9.2): a wake for when the organization stores
//! something, and the call that ends a removed device's connections. Its
//! cursors are sealed by the host ([`super::cursor`]).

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

#[cfg(test)]
mod tests {
    use super::*;

    /// A wait ends as soon as the organization stores something, and not
    /// before, unless its time is up.
    #[test]
    fn a_wait_ends_when_something_is_stored() {
        let wake = Arc::new(Wake::default());
        let seen = wake.count();
        let started = std::time::Instant::now();
        wake.wait_past(seen, Duration::from_millis(30));
        assert!(started.elapsed() >= Duration::from_millis(30));

        let rising = Arc::clone(&wake);
        let riser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            rising.rise();
        });
        let started = std::time::Instant::now();
        wake.wait_past(seen, Duration::from_secs(30));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(wake.count(), seen + 1);
        riser.join().unwrap();
    }
}
