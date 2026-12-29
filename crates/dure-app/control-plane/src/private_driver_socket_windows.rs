//! Rendezvous pipes shared by managed provider process drivers on Windows.
//!
//! A pipe is no file: its name is free again once the last end of it closed,
//! and its access list, not a folder's, keeps other accounts out.

use std::path::Path;

use hmux_local_platform::transport::windows_named_pipe::has_free_end;

#[path = "private_driver_socket/windows_endpoint.rs"]
mod endpoint;
pub(crate) use endpoint::{
    bind_endpoint, cleanup_socket, enlarge_send_buffer, validate_socket_target,
};

/// Whether the pipe at `path` waits for a client.
pub(crate) fn is_listening(path: &Path) -> bool {
    has_free_end(path)
}

/// Why nobody can be waited for at an address. A pipe gives no reason before a
/// client connects, and that one checks whose it is.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Unfit {
    #[expect(dead_code, reason = "a pipe's name can't be taken by a file")]
    Taken,
    #[expect(dead_code, reason = "a pipe that can't be used yet is not there yet")]
    Unusable,
}

/// Whether a provider's own server listens at `path` yet.
pub(crate) fn own_listener(path: &Path) -> Result<bool, Unfit> {
    Ok(has_free_end(path))
}
