use dure_control_plane::agent_conversation;

#[path = "../src/json_rpc_socket_client.rs"]
#[allow(
    dead_code,
    reason = "these cases project incoming messages without opening a connection"
)]
mod json_rpc_socket_client;

#[allow(
    dead_code,
    reason = "the bridge also drives the projection from live events"
)]
mod codex_timeline_bridge {
    mod edited_files;
    mod pending;
    mod projection;
    #[path = "../../src/codex_timeline_bridge/turn_failure.rs"]
    mod turn_failure;
}
