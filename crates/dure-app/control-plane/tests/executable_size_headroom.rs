//! The backend refuses to start from an executable over the identity bound,
//! and a Linux debug build keeps its line tables and symbol names inside the
//! executable. This fails while there is still room, with the size and what to
//! do, instead of every test that starts a real backend failing at once with
//! the refusal (#1578).
//!
//! It measures the backend its own profile builds: with `--profile dev`, as the
//! gate runs it, one optimized as `cargo build` does. A plain `cargo test`
//! leaves this crate unoptimized, and its backend much larger.

use std::io::Write;

use dure_control_plane::MAX_LOCAL_EXECUTABLE_BYTES;

const MIB: u64 = 1024 * 1024;
const MINIMUM_HEADROOM_BYTES: u64 = 16 * MIB;

#[test]
fn the_backend_executable_stays_well_under_the_identity_bound() {
    let executable = env!("CARGO_BIN_EXE_dure-control-plane");
    let size = std::fs::metadata(executable).unwrap().len();
    let mib = |bytes: u64| bytes as f64 / MIB as f64;
    // Not println!, which a passing test keeps to itself: every run's log shows
    // how much room is left.
    writeln!(
        std::io::stderr(),
        "the backend is {size} bytes ({:.1} MiB) of at most {:.0} MiB",
        mib(size),
        mib(MAX_LOCAL_EXECUTABLE_BYTES - MINIMUM_HEADROOM_BYTES),
    )
    .unwrap();
    assert!(
        size + MINIMUM_HEADROOM_BYTES <= MAX_LOCAL_EXECUTABLE_BYTES,
        "{executable} is {size} bytes ({:.1} MiB). The backend refuses an executable over \
         {:.0} MiB as its identity, its own included, and then cannot start; this build must \
         stay at least {:.0} MiB under that. If this was a plain `cargo test`, run it with \
         `--profile dev`, as the gate does. Otherwise make it smaller (the dev profile in \
         crates/dure-app/Cargo.toml, or fewer or lighter dependencies) rather than raising the \
         bound.",
        mib(size),
        mib(MAX_LOCAL_EXECUTABLE_BYTES),
        mib(MINIMUM_HEADROOM_BYTES),
    );
}

/// A Linux debug build links its debug sections compressed (build.rs), and a
/// macOS one leaves its line tables in the object files; a backtrace must still
/// read them to name the function, file and line.
#[cfg(any(all(target_os = "linux", target_env = "gnu"), target_os = "macos"))]
#[test]
fn a_backtrace_still_names_the_file_and_line() {
    let (backtrace, line) = (std::backtrace::Backtrace::force_capture(), line!());
    let backtrace = backtrace.to_string();
    let here = format!("executable_size_headroom.rs:{line}:");
    assert!(
        backtrace.contains(&here),
        "a backtrace should name {here}, and reads:\n{backtrace}"
    );
    assert!(
        backtrace.contains("a_backtrace_still_names_the_file_and_line"),
        "a backtrace should name this test's function, and reads:\n{backtrace}"
    );
}
