#[path = "support/backend_log.rs"]
mod support;
use support::*;

// Keep the library's test names separate from the whole-process backend_log program.
#[path = "backend_log_events"]
mod backend_log {
    mod event {
        mod tests;
    }
    mod tests;
}
