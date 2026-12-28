//! Rendezvous pipes shared by managed provider process drivers on Windows.
//!
//! A pipe is no file: its name is free again once the last end of it closed,
//! and its access list, not a folder's, keeps other accounts out.

use std::io;
use std::path::Path;

use hmux_local_platform::transport::windows_named_pipe::{
    has_free_end, is_pipe_busy, keep_to_this_account,
};

#[path = "private_driver_socket/windows_endpoint.rs"]
mod endpoint;
pub(crate) use endpoint::{
    bind_endpoint, cleanup_socket, enlarge_send_buffer, validate_socket_target,
};

/// Whether the pipe at `path` waits for a client.
pub(crate) fn is_listening(path: &Path) -> bool {
    has_free_end(path)
}

/// Whether the program this process started serves `path` for this account
/// alone, or nothing while nobody serves it yet. Node can't keep its own pipes
/// to one account, so this does it.
pub(crate) fn served_by(path: &Path, program: u32) -> Option<bool> {
    match keep_to_this_account(path, program) {
        Ok(()) => Some(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound || is_pipe_busy(&error) => None,
        Err(_) => Some(false),
    }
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
