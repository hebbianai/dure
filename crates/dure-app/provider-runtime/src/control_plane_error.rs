use std::io;

use dure_private_files::NotOwnerOnly;

#[derive(Debug)]
pub enum ControlPlaneError {
    Io(io::Error),
    Invalid(&'static str),
    Message(String),
    /// The gateway was sent to a backend generation that no longer runs
    /// there: another generation of that backend replaced it.
    BackendReplaced,
    /// The backend and this command don't take each other on Windows, where
    /// one runs as administrator and the other does not.
    OtherRights,
    /// A generation runs under another process, which holds its lock: the
    /// one a serve was started for (#2119), or the source of a staged
    /// activation that has to have stopped (#1995).
    GenerationRunning,
    /// Another process held the descriptor transition for longer than this
    /// command waits.
    TransitionBusy,
}

impl ControlPlaneError {
    /// The status a command that failed with this error exits with.
    pub fn exit_status(&self) -> i32 {
        match self {
            Self::BackendReplaced => dure_app_protocol::BACKEND_GATEWAY_REPLACED_EXIT_STATUS_V1,
            Self::OtherRights => dure_app_protocol::BACKEND_GATEWAY_OTHER_RIGHTS_EXIT_STATUS_V1,
            Self::GenerationRunning => dure_app_protocol::SERVICE_GENERATION_RUNNING_EXIT_STATUS_V1,
            Self::Io(_) | Self::Invalid(_) | Self::Message(_) | Self::TransitionBusy => 1,
        }
    }
}

impl std::fmt::Display for ControlPlaneError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Invalid(message) => formatter.write_str(message),
            Self::Message(message) => formatter.write_str(message),
            Self::BackendReplaced => {
                formatter.write_str("gateway backend generation does not match")
            }
            Self::OtherRights => {
                dure_backend_client::local_stream::PeerRefused::OtherRights.fmt(formatter)
            }
            Self::GenerationRunning => {
                formatter.write_str("control-plane generation is already running")
            }
            Self::TransitionBusy => {
                formatter.write_str("another control-plane transition is under way")
            }
        }
    }
}

impl std::error::Error for ControlPlaneError {}

impl From<NotOwnerOnly> for ControlPlaneError {
    fn from(error: NotOwnerOnly) -> Self {
        match error {
            NotOwnerOnly::Io(error) => Self::Io(error),
            NotOwnerOnly::Refused(reason) => Self::Invalid(reason),
        }
    }
}

impl From<io::Error> for ControlPlaneError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
