//! Waits the multi-process smokes share.

use std::time::Duration;

/// How long a wait for a state another process publishes (a lifecycle, a
/// retirement, screen text or a frame, a marker file, a receipt, a process or
/// lock going away) may run before the test fails as hung. Each such wait
/// ends on the state itself, so a Host that never reaches it still fails, and
/// none of them measures how fast a runner is.
pub const STATE_WAIT: Duration = Duration::from_secs(60);
/// The session projections a surface subscribes to. They can land while a
/// test waits for something else: the Host's 750 ms process inspection, for
/// one, replaces the launch-fallback working directory at a time of its own.
#[cfg(feature = "terminal-state-stream")]
pub fn is_session_projection(body: &hmux_host::local_protocol::FrameBody) -> bool {
    use hmux_host::local_protocol::FrameBody;
    matches!(
        body,
        FrameBody::WorkingDirectory(_)
            | FrameBody::AgentIdentity(_)
            | FrameBody::AgentRuntimeState(_)
            | FrameBody::ProviderConversationIdentity(_)
    )
}
