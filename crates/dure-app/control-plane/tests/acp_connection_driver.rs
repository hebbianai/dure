// Load ACP from its source directory so its relay resolves beside it.
// Only the Unix tests launch a process and connect to the driver.
#[cfg_attr(windows, allow(dead_code))]
#[path = "../../provider-runtime/src"]
mod drivers {
    pub(crate) mod acp_connection_driver;
    pub(crate) mod stdio_connection_driver;

    #[cfg(unix)]
    #[path = "../../control-plane/src/fixture_executable.rs"]
    pub(crate) mod fixture_executable;
    // Only the private root and a subset of client operations are used here.
    #[cfg(unix)]
    #[allow(dead_code)]
    pub(crate) mod fixture_files;
    #[cfg(unix)]
    #[allow(dead_code)]
    pub(crate) mod json_rpc_socket_client;

    // Other drivers use the rest of the socket operations.
    #[allow(dead_code)]
    #[cfg_attr(windows, path = "private_driver_socket/windows_endpoint.rs")]
    pub(crate) mod private_driver_socket;
    #[path = "provider_account_process/invocation.rs"]
    pub(crate) mod provider_account_process;
}

#[path = "../../provider-runtime/src/structured_provider_runtime/agent_id.rs"]
mod structured_provider_runtime;

#[cfg(unix)]
use drivers::{fixture_executable, fixture_files, json_rpc_socket_client};
use drivers::{private_driver_socket, provider_account_process};

// Preserve both paths for filters, including the shared receipt test.
mod acp_connection_driver {
    use crate::drivers::acp_connection_driver::*;
    mod tests;
}

#[path = "acp_connection_driver"]
mod stdio_connection_driver {
    pub(crate) use crate::drivers::stdio_connection_driver::*;

    #[path = "stdio_tests.rs"]
    mod tests;
}
