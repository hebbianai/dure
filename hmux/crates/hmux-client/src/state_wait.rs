//! The bound the tests of `hmux-client` and `hmux-runtime` share for a wait on
//! a state another thread or process reaches.

use std::time::Duration;

/// How long a wait for a state another thread or process reaches (a lifecycle,
/// a retirement, a message, screen text or a frame, a marker file, a receipt, a
/// process or lock going away) may run before the test fails as hung. Each such wait
/// ends on the state itself, so one that is never reached still fails, and
/// none of them measures how fast a machine is. A wait that shows something
/// does not happen, one that measures time, and a time a test hands to the
/// code it tests keep their own durations.
pub const STATE_WAIT: Duration = Duration::from_secs(60);
