#[allow(dead_code, reason = "only the script writer is used on Windows")]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;

// Compile just the observer's rules and host adapter. Each test module
// includes its implementation so private items and test names stay local.
mod pull_requests {
    mod cadence;
    mod derive;
    mod forge;
    #[allow(dead_code, reason = "the service also uses the branch key and claims")]
    mod watch;

    use cadence::host_time;
}
