use dure_control_plane::agent_conversation;

#[path = "../../provider-runtime/src/json_rpc_socket_client.rs"]
#[allow(
    dead_code,
    reason = "these cases project incoming messages without opening a connection"
)]
mod json_rpc_socket_client;

#[allow(
    dead_code,
    reason = "the bridge also drives the projection from live events"
)]
#[path = "codex_timeline_bridge/mod.rs"]
mod codex_timeline_bridge;
