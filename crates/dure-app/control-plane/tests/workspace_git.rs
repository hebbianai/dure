// Only the script writer is used on Windows.
#[allow(dead_code)]
#[path = "../src/fixture_executable.rs"]
mod fixture_executable;

// Load the module from its normal source directory so its children resolve too.
#[path = "../../provider-runtime/src"]
mod source {
    // The checkout tests don't call every entry point used by the control plane.
    #[allow(dead_code)]
    pub(crate) mod workspace_git;
}

// Preserve the test paths used by filters and the recovery fixture's child process.
mod workspace_git {
    mod tests;
}
