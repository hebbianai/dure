//! Waits the multi-process smokes share.

#[path = "state_wait.rs"]
mod state_wait;
pub use state_wait::STATE_WAIT;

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
