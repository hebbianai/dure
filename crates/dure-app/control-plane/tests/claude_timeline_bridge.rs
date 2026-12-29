use dure_control_plane::{claude_sdk_host_supervisor, managed_conversation_identity};

#[path = "../../provider-runtime/src/agent_conversation"]
mod agent_conversation {
    pub(crate) use dure_control_plane::agent_conversation::*;

    mod unanswered;
    pub(crate) use unanswered::{STEER_UNANSWERED, steer_unanswered};
}

#[path = "../../provider-runtime/src/agent_turn_model/model_name.rs"]
mod agent_turn_model;
#[path = "../../provider-runtime/src/backend_endpoint.rs"]
mod backend_runtime_root;
#[path = "../../provider-runtime/src/claude_sdk_host_client.rs"]
#[allow(
    dead_code,
    reason = "the bridge tests only need the host client over a local stream"
)]
mod claude_sdk_host_client;
#[path = "../../provider-runtime/src/fixture_stream.rs"]
mod fixture_stream;
#[path = "../../provider-runtime/src/timeline_bridge_test_support/receipts.rs"]
mod timeline_bridge_test_support;

#[allow(
    dead_code,
    reason = "the host also drives the bridge during attachment"
)]
#[path = "claude_timeline_bridge/mod.rs"]
mod claude_timeline_bridge;
