#[path = "support/backend_log.rs"]
mod support;
use support::*;

#[cfg(unix)]
use dure_private_files::assert_owner_directory;
use file_access::{made_or_opened, may_run};

#[cfg_attr(unix, path = "../src/backend_runtime_root.rs")]
#[cfg_attr(windows, path = "../src/backend_runtime_root_windows.rs")]
// The host and its stream fixtures only need the endpoint addresses.
#[allow(dead_code)]
mod backend_runtime_root;
#[path = "../../provider-runtime/src/fixture_stream.rs"]
mod fixture_stream;

// Load the supervisor beside its lease module. The tests exercise only
// part of the host interfaces used by the control plane.
#[path = "../../provider-runtime/src"]
#[allow(dead_code)]
mod source {
    pub(crate) mod claude_sdk_host_client;
    pub(crate) mod claude_sdk_host_supervisor;
    pub(crate) mod exact_path;
}
use source::exact_path;

// Keep the names used by test filters, including the lease tests on Windows.
mod claude_sdk_host_client {
    mod tests;
}
mod claude_sdk_host_supervisor {
    pub(crate) use crate::source::claude_sdk_host_supervisor::ClaudeSdkHostLease;

    mod lease {
        mod tests;
    }
    #[cfg(unix)]
    mod tests;
}
