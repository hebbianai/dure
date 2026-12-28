//! A backend behind its pipe, checked by who owns the pipe. Dure's command line
//! reaches it through this process: Node can't tell who serves a pipe, nor keep
//! the other end from acting as its client.

use dure_backend_client::local_stream::{
    LocalStream, PeerRefused, connect_to_own, is_pipe_of_a_backend,
};

use crate::{ControlPlaneError, GatewayOptions};

/// A backend that was replaced is no pipe any more, which is `NotFound`: the
/// command line then reads the backend's record again, as it does on macOS and
/// Linux, where it reaches the socket without a gateway.
pub(super) async fn open(options: &GatewayOptions) -> Result<LocalStream, ControlPlaneError> {
    if !is_pipe_of_a_backend(&options.socket_path) {
        return Err(ControlPlaneError::Invalid(
            "gateway endpoint identity is invalid",
        ));
    }
    connect_to_own(&options.socket_path)
        .await
        .map_err(|error| match refusal(&error) {
            Some(PeerRefused::OtherRights) => ControlPlaneError::OtherRights,
            _ => error.into(),
        })
}

fn refusal(error: &std::io::Error) -> Option<&PeerRefused> {
    error.get_ref()?.downcast_ref()
}

/// A caller that ended closes this process's input, after which the answer is
/// waited for no longer than its deadline.
pub(super) async fn output_closed() {
    std::future::pending().await
}
