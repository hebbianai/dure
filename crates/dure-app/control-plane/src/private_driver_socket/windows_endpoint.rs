use std::path::Path;

use dure_backend_client::local_stream::{LocalListener, LocalStream};
use hmux_local_platform::transport::windows_named_pipe::has_free_end;

pub(crate) fn validate_socket_target(path: &Path) -> Result<(), &'static str> {
    let local = path
        .to_str()
        .and_then(|address| address.strip_prefix(r"\\.\pipe\"))
        .is_some_and(|name| !name.is_empty() && !name.contains(['\\', '/']));
    if !local || has_free_end(path) {
        return Err("socket_target_invalid");
    }
    Ok(())
}

/// Its name must be free, and only this account may open it.
pub(crate) fn bind_endpoint(path: &Path) -> Result<LocalListener, &'static str> {
    LocalListener::bind(path).map_err(|_| "endpoint_bind_failed")
}

/// Nothing is left of a pipe whose ends closed.
pub(crate) fn cleanup_socket(_path: &Path) {}

/// A pipe's buffers are set where it is made, and grow with what is written.
pub(crate) fn enlarge_send_buffer(_stream: &LocalStream) {}
