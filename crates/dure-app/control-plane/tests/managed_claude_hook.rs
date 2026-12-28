use dure_control_plane::{ControlPlaneError, person_home};

// The broker fixtures only write executables.
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;
#[path = "../src/primary_checkout.rs"]
mod primary_checkout;
// Coalescing uses only the private file checks and replacement.
#[allow(dead_code)]
#[path = "../src/private_record.rs"]
mod private_record;
#[cfg(unix)]
#[path = "../src/workflow_tests/hmux_query/process.rs"]
mod process;
#[path = "../src/wall_clock.rs"]
mod wall_clock;
use wall_clock::now_ms;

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
