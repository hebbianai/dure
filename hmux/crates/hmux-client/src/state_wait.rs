//! The bound this crate's tests share for a wait on another thread or process.

use std::time::Duration;

/// How long a wait for a state another thread or process reaches (a message, a
/// published record, a lock let go, a pid file, a started or ended program) may
/// run before the test fails as hung. Each such wait ends on the state itself,
/// so a state that is never reached still fails its test, and none of them
/// measures how fast a machine is.
///
/// A wait that shows something does not happen, one that measures time, and a
/// time a test hands to the code it tests keep their own durations.
pub(crate) const STATE_WAIT: Duration = Duration::from_secs(60);
