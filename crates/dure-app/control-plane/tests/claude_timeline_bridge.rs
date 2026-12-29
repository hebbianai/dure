use dure_control_plane::{claude_sdk_host_supervisor, managed_conversation_identity};

#[path = "../src/agent_conversation"]
mod agent_conversation {
    pub(crate) use dure_control_plane::agent_conversation::*;

    mod unanswered;
    pub(crate) use unanswered::{STEER_UNANSWERED, steer_unanswered};
}

#[path = "../src/agent_turn_model/model_name.rs"]
mod agent_turn_model;
#[path = "../src/backend_endpoint.rs"]
mod backend_runtime_root;
#[path = "../src/claude_sdk_host_client.rs"]
#[allow(
    dead_code,
    reason = "the bridge tests only need the host client over a local stream"
)]
mod claude_sdk_host_client;
#[path = "../src/fixture_stream.rs"]
mod fixture_stream;
#[path = "../src/timeline_bridge_test_support/receipts.rs"]
mod timeline_bridge_test_support;

#[allow(
    dead_code,
    reason = "the host also drives the bridge during attachment"
)]
mod claude_timeline_bridge {
    #[path = "../../src/claude_timeline_bridge/turn_settings.rs"]
    mod turn_settings;
    include!("../src/claude_timeline_bridge.rs");

    mod tests;
}
