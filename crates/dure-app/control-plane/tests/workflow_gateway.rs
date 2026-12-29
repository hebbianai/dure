use dure_control_plane::ControlPlaneError;

#[path = "../src/backend_endpoint.rs"]
mod backend_runtime_root;
#[path = "../src/fixture_stream.rs"]
mod fixture_stream;
#[cfg(unix)]
#[path = "../src/gateway/output.rs"]
mod output;
#[path = "../src/gateway/relay.rs"]
mod relay;
#[path = "../src/request_deadlines.rs"]
mod request_deadlines;

mod workflow_tests {
    mod gateway_relay_tests;
}
