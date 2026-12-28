#![cfg(unix)]

// Only the executable permission check and the fixture writer are needed.
#[allow(dead_code)]
#[path = "../src/exact_path.rs"]
mod exact_path;
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;
use exact_path::may_run;

// These tests start a relay session directly, without the command-line parser.
#[allow(dead_code)]
#[path = "../src/claude_process_relay.rs"]
mod relay;

mod claude_process_relay {
    mod tests;
}
