//! A backend behind its pipe, checked by who owns the pipe. Dure's command line
//! reaches it through this process: Node can't tell who serves a pipe, nor keep
//! the other end from acting as its client.

use dure_backend_client::local_stream::{LocalStream, connect_to_own};

use crate::{ControlPlaneError, GatewayOptions, backend_runtime_root};

pub(super) async fn open(options: &GatewayOptions) -> Result<LocalStream, ControlPlaneError> {
    if !backend_runtime_root::is_pipe_of_a_backend(&options.socket_path) {
        return Err(ControlPlaneError::Invalid(
            "gateway endpoint identity is invalid",
        ));
    }
    Ok(connect_to_own(&options.socket_path).await?)
}

/// A caller that ended closes this process's input, after which the answer is
/// waited for no longer than its deadline.
pub(super) async fn output_closed() {
    std::future::pending().await
}
