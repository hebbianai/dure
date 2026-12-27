//! The bytes between a client on another computer, whose `ssh` starts this
//! process, and this computer's backend.

use std::fs;
use std::io;
use std::os::unix::fs::FileTypeExt as _;
use std::path::Path;

use dure_backend_client::local_stream::serves_this_account;
use dure_private_files::owner_only;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _};
use tokio::net::UnixStream;
use tokio::time::{Duration, timeout};

use crate::{
    ControlPlaneError, GatewayOptions, REQUEST_DEADLINE, REQUEST_IO_TIMEOUT,
    WORKFLOW_REQUEST_DEADLINE, backend_runtime_root, read_descriptor, request_execution,
    valid_generation,
};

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

#[cfg(test)]
pub(crate) async fn relay_gateway<R, W>(
    stream: UnixStream,
    input: R,
    output: W,
) -> Result<(), ControlPlaneError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    relay_gateway_watching(stream, input, output, std::future::pending()).await
}

pub(crate) async fn relay_gateway_watching<R, W, F>(
    stream: UnixStream,
    mut input: R,
    mut output: W,
    output_closed: F,
) -> Result<(), ControlPlaneError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    F: std::future::Future<Output = ()>,
{
    let (mut backend_read, mut backend_write) = stream.into_split();
    let upload = async {
        tokio::io::copy(&mut input, &mut backend_write).await?;
        backend_write.shutdown().await
    };
    let download = async {
        tokio::io::copy(&mut backend_read, &mut output).await?;
        output.flush().await
    };
    tokio::pin!(upload);
    tokio::pin!(download);
    tokio::pin!(output_closed);
    // The gateway relays bytes without reading the operation, so after the
    // request is sent it waits as long as any operation's response may take.
    let response_deadline =
        request_execution::longest_response_deadline(REQUEST_DEADLINE, WORKFLOW_REQUEST_DEADLINE)
            + REQUEST_IO_TIMEOUT;
    let broken_pipe = || ControlPlaneError::Io(io::Error::from(io::ErrorKind::BrokenPipe));
    tokio::select! {
        biased;
        downloaded = &mut download => downloaded?,
        uploaded = &mut upload => {
            uploaded?;
            tokio::select! {
                biased;
                downloaded = timeout(response_deadline, &mut download) => {
                    downloaded
                        .map_err(|_| ControlPlaneError::Invalid("gateway response timed out"))??;
                }
                () = &mut output_closed => return Err(broken_pipe()),
            }
        }
        () = &mut output_closed => return Err(broken_pipe()),
    }
    Ok(())
}

async fn gateway_with_io<R, W, F>(
    options: GatewayOptions,
    input: R,
    output: W,
    output_closed: F,
) -> Result<(), ControlPlaneError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    F: std::future::Future<Output = ()>,
{
    if !valid_generation(&options.expected_generation) {
        return Err(ControlPlaneError::Invalid(
            "gateway endpoint identity is invalid",
        ));
    }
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
    let stream = UnixStream::connect(&options.socket_path).await?;
    serves_this_account(&stream)
        .map_err(|_| ControlPlaneError::Invalid("gateway backend peer is not the current owner"))?;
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
    relay_gateway_watching(stream, input, output, output_closed).await
}

pub async fn gateway(options: GatewayOptions) -> Result<(), ControlPlaneError> {
    gateway_with_io(
        options,
        tokio::io::stdin(),
        tokio::io::stdout(),
        output_peer_closed(libc::STDOUT_FILENO),
    )
    .await
}
