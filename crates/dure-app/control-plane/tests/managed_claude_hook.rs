use dure_control_plane::{ControlPlaneError, person_home};

#[cfg(unix)]
#[path = "../src/workflow_tests/hmux_query/blocked_worker.rs"]
mod blocked_worker;
// The broker fixtures only write executables.
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;
#[path = "../../provider-runtime/src/primary_checkout.rs"]
mod primary_checkout;
// Coalescing uses only the private file checks and replacement.
#[allow(dead_code)]
#[path = "../../provider-runtime/src/private_record.rs"]
mod private_record;
#[path = "../../provider-runtime/src/wall_clock.rs"]
mod wall_clock;
use wall_clock::now_ms;

/// The fixture's limit for a hang, as in the library's workflow tests.
#[cfg(unix)]
const HANG_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

#[path = "../src"]
mod source {
    // The tests exercise the hook without its standard input entry point.
    #[allow(dead_code)]
    pub(crate) mod managed_claude_hook;
}

mod managed_claude_hook {
    use crate::source::managed_claude_hook::session_fence;

    mod coalescing {
        mod tests;
    }
    mod short_summary;
    mod tests;
}
