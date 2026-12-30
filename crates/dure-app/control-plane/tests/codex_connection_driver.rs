#[path = "../../provider-runtime/src/backend_endpoint.rs"]
mod backend_runtime_root;
#[path = "../../provider-runtime/src/codex_app_server_protocol"]
mod codex_app_server_protocol {
    mod developer_instructions;
    mod thread_history;

    pub(crate) use developer_instructions::{
        ATTACHED_FILES, config_read_params, configured_developer_instructions,
        join_developer_instructions,
    };
    pub(crate) use thread_history::{thread_turns_paged, whole_thread_params};
}
#[path = "../../provider-runtime/src/codex_timeline_bridge/turn_failure.rs"]
mod codex_timeline_bridge;
#[path = "../../provider-runtime/src/fixture_stream.rs"]
mod fixture_stream;
// The driver uses only part of the client API.
#[allow(dead_code)]
#[path = "../../provider-runtime/src/json_rpc_socket_client.rs"]
mod json_rpc_socket_client;
#[path = "../../provider-runtime/src/primary_checkout.rs"]
mod primary_checkout;

// Keep the shared modules' own tests separate from the driver's.
#[path = "../../provider-runtime/src"]
mod source {
    pub(crate) mod codex_connection_driver_protocol;
    // Other drivers use the remaining socket operations.
    #[allow(dead_code)]
    #[cfg(unix)]
    pub(crate) mod private_driver_socket;
    #[cfg(windows)]
    #[path = "private_driver_socket/windows_endpoint.rs"]
    pub(crate) mod private_driver_socket;
}
use source::{codex_connection_driver_protocol, private_driver_socket};

// The tests exercise the driver without launching its command-line entry points.
#[allow(dead_code)]
#[path = "../../provider-runtime/src/codex_connection_driver/driver.rs"]
mod driver;
#[path = "../../provider-runtime/src/codex_connection_driver/driver_fixture.rs"]
mod driver_fixture;

// Keep the original paths for test filters.
mod codex_connection_driver {
    mod tests;
    #[cfg(windows)]
    mod windows;
    mod state {
        mod tests;
    }
    mod native {
        mod tests;
        mod diagnostics {
            mod tests;
        }
        mod lifecycle {
            mod tests;
        }
        mod progress {
            mod tests;
        }
    }
}
