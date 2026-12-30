#![cfg(unix)]

// Only the executable permission check and the fixture writer are needed.
#[allow(dead_code)]
#[path = "../../provider-runtime/src/file_access.rs"]
mod file_access;
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;
use dure_control_plane::ControlPlaneError;
use file_access::may_run;

// These tests start a relay session directly, without the command-line parser.
#[allow(dead_code)]
#[path = "../src/claude_process_relay.rs"]
mod relay;

mod claude_process_relay {
    mod tests;
}
