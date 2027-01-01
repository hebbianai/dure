//! A backend behind its socket, checked by the folder the socket is in.

use std::fs;
use std::os::unix::fs::FileTypeExt as _;
use std::path::Path;

use dure_backend_client::local_stream::{LocalStream, serves_this_account};
use dure_private_files::owner_only;
use tokio::time::Duration;

use crate::{ControlPlaneError, GatewayOptions, backend_runtime_root, read_descriptor};

fn assert_owner_socket(path: &Path) -> Result<(), ControlPlaneError> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_socket() {
        return Err(ControlPlaneError::Invalid(
            "gateway endpoint must be a Unix socket",
        ));
    }
    if !owner_only(&metadata) {
        return Err(ControlPlaneError::Invalid(
            "gateway endpoint must be owner-only",
        ));
    }
    Ok(())
}

const GATEWAY_OUTPUT_POLL_INTERVAL: Duration = Duration::from_millis(100);

fn is_pipe_or_socket(fd: std::os::fd::RawFd) -> bool {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 {
        return false;
    }
    let mode = unsafe { stat.assume_init().st_mode } & libc::S_IFMT;
    mode == libc::S_IFIFO || mode == libc::S_IFSOCK
}

fn output_reader_gone(fd: std::os::fd::RawFd) -> bool {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLOUT,
        revents: 0,
    };
    let polled = unsafe { libc::poll(&mut pfd, 1, 0) };
    polled > 0 && (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0
}

/// Resolves once `fd` (a pipe or Unix socket whose reader is the gateway's
/// caller, such as `sshd`) has no reader left. Never resolves for other file
/// descriptors such as regular files or `/dev/null`.
pub(crate) async fn output_peer_closed(fd: std::os::fd::RawFd) {
    if !is_pipe_or_socket(fd) {
        std::future::pending::<()>().await;
        return;
    }
    let mut interval = tokio::time::interval(GATEWAY_OUTPUT_POLL_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        if output_reader_gone(fd) {
            return;
        }
    }
}

pub(super) async fn output_closed() {
    output_peer_closed(libc::STDOUT_FILENO).await;
}

pub(super) async fn open(options: &GatewayOptions) -> Result<LocalStream, ControlPlaneError> {
    let socket_parent = options
        .socket_path
        .parent()
        .ok_or(ControlPlaneError::Invalid(
            "gateway endpoint identity is invalid",
        ))?;
    let backend_root = backend_runtime_root::resolve_socket_parent(socket_parent)?;
    let descriptor_path = backend_root.durable().join("control-plane.json");
    let descriptor = read_descriptor(&descriptor_path)?
        .ok_or(ControlPlaneError::Invalid("control plane is unavailable"))?;
    // Another generation running at this root replaced the one the caller
    // pinned, so the caller can pin the new one. Its own status says so.
    if descriptor.generation != options.expected_generation {
        return Err(ControlPlaneError::BackendReplaced);
    }
    if descriptor.socket_path != options.socket_path {
        return Err(ControlPlaneError::Invalid(
            "gateway backend socket does not match",
        ));
    }
    assert_owner_socket(&options.socket_path)?;
    let stream = LocalStream::connect(&options.socket_path).await?;
    serves_this_account(&stream)
        .map_err(|_| ControlPlaneError::Invalid("gateway backend peer is not the current owner"))?;
    if options.server_once || options.server_apps {
        let peer = dure_backend_client::peer::request_process(&stream);
        if !peer.is_some_and(|peer| peer.process_id == descriptor.process_id) {
            return Err(ControlPlaneError::Invalid("Work gateway backend changed"));
        }
    }
    let observed = read_descriptor(&descriptor_path)?
        .ok_or(ControlPlaneError::Invalid("control plane is unavailable"))?;
    // Replaced while the gateway connected: the same answer as before it did.
    if observed.generation != options.expected_generation {
        return Err(ControlPlaneError::BackendReplaced);
    }
    if observed != descriptor {
        return Err(ControlPlaneError::Invalid(
            "control-plane descriptor changed before gateway relay",
        ));
    }
    Ok(stream)
}
