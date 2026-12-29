#[path = "../../provider-runtime/src/backend_endpoint.rs"]
mod backend_runtime_root;
// Other library tests also use the connected pair fixture.
#[allow(dead_code)]
#[path = "../../provider-runtime/src/fixture_stream.rs"]
mod fixture_stream;

// The library uses additional client operations.
#[allow(dead_code)]
#[path = "../../provider-runtime/src/json_rpc_socket_client.rs"]
mod client;

// Preserve the library's test names for existing filters.
mod json_rpc_socket_client {
    mod tests;
}
