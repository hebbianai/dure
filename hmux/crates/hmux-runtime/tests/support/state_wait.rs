//! The bound the multi-process tests share for a wait on published state.

use std::time::Duration;

/// How long a wait for a state another process publishes (a lifecycle, a
/// retirement, screen text or a frame, a marker file, a receipt, a process or
/// lock going away) may run before the test fails as hung. Each such wait
/// ends on the state itself, so a Host that never reaches it still fails, and
/// none of them measures how fast a runner is.
pub const STATE_WAIT: Duration = Duration::from_secs(60);
