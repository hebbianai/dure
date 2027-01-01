//! The bytes between a client that starts this process and this computer's
//! backend: a client on another computer through its `ssh`, and on Windows
//! Dure's own command line.

use std::io;

use dure_backend_client::local_stream::LocalStream;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::time::timeout;

#[cfg(unix)]
#[path = "gateway/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "gateway/windows.rs"]
mod platform;

#[cfg(all(test, unix))]
pub(crate) use platform::output_peer_closed;

use crate::{
    ControlPlaneError, GatewayOptions, REQUEST_DEADLINE, REQUEST_IO_TIMEOUT,
    WORKFLOW_REQUEST_DEADLINE, request_execution, valid_generation,
};

#[cfg(test)]
pub(crate) async fn relay_gateway<R, W>(
    stream: LocalStream,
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
    stream: LocalStream,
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
        let mut answered = 0;
        let mut buffer = vec![0; 8 * 1024];
        loop {
            match backend_read.read(&mut buffer).await {
                Ok(0) => break,
                Ok(read) => {
                    output.write_all(&buffer[..read]).await?;
                    output.flush().await?;
                    answered += read;
                }
                // A backend that hangs up with input unread resets the
                // connection, but only after everything it wrote was read.
                Err(error) if answered > 0 && error.kind() == io::ErrorKind::ConnectionReset => {
                    break;
                }
                Err(error) => return Err(error),
            }
        }
        io::Result::Ok(answered)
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
        downloaded = &mut download => {
            downloaded?;
        }
        uploaded = &mut upload => {
            let answered = tokio::select! {
                biased;
                downloaded = timeout(response_deadline, &mut download) => downloaded
                    .map_err(|_| ControlPlaneError::Invalid("gateway response timed out"))?,
                () = &mut output_closed => return Err(broken_pipe()),
            };
            // The backend may answer and hang up before the end of the input
            // is passed on, which then fails. The answer counts, not that.
            if !matches!(answered, Ok(1..)) {
                uploaded?;
                answered?;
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
    let stream = platform::open(&options).await?;
    relay_gateway_watching(stream, input, output, output_closed).await
}

pub async fn gateway(options: GatewayOptions) -> Result<(), ControlPlaneError> {
    if options.server_once || options.server_apps {
        return server_once(options).await;
    }
    gateway_with_io(
        options,
        tokio::io::stdin(),
        tokio::io::stdout(),
        platform::output_closed(),
    )
    .await
}

#[cfg(not(unix))]
async fn server_once(_: GatewayOptions) -> Result<(), ControlPlaneError> {
    Err(ControlPlaneError::Invalid("Work gateway unavailable"))
}

/// Prove the socket before inviting any input. The same socket carries just
/// one line. Read directly into the wiping allocation, bypassing buffered stdin.
#[cfg(unix)]
async fn server_once(options: GatewayOptions) -> Result<(), ControlPlaneError> {
    serve_once(options, tokio::io::stdout()).await
}

#[cfg(unix)]
pub(crate) async fn serve_once(
    options: GatewayOptions,
    mut output: impl AsyncWrite + Unpin,
) -> Result<(), ControlPlaneError> {
    use dure_backend_client::{SERVER_FRAME, SERVER_READY, WipedBytes, peer::BackendProgram};
    use std::os::fd::AsFd as _;

    let invalid = || ControlPlaneError::Invalid("Work gateway unavailable");
    if !valid_generation(&options.expected_generation)
        || (!options.server_apps && !crate::phone_hub::personal_secret::served())
    {
        return Err(invalid());
    }
    let mut stream = platform::open(&options).await?;
    #[cfg(target_os = "linux")]
    let program = BackendProgram::installed(std::env::current_exe()?.canonicalize()?);
    #[cfg(target_os = "macos")]
    let program = Some(BackendProgram::Release);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let program: Option<BackendProgram> = None;
    let program = program.ok_or_else(invalid)?;
    let prove = || {
        program
            .prove_request(&stream, &options.socket_path)
            .ok_or_else(invalid)
    };
    let peer = prove()?;
    if options.server_apps {
        use dure_backend_client::{APPS_READY, SERVER_APPS};
        use tokio::io::{AsyncBufReadExt as _, BufReader};
        if !crate::control_plane_capabilities()
            .iter()
            .any(|c| c == SERVER_APPS)
        {
            return Err(invalid());
        }
        output.write_all(APPS_READY).await?;
        output.flush().await?;
        let mut input = BufReader::new(tokio::io::stdin());
        let mut line = WipedBytes(Vec::new());
        timeout(
            REQUEST_IO_TIMEOUT,
            (&mut input)
                .take(crate::MAX_REQUEST_BYTES + 1)
                .read_until(b'\n', &mut line.0),
        )
        .await
        .map_err(|_| invalid())??;
        if line.0.len() as u64 > crate::MAX_REQUEST_BYTES
            || !line.0.ends_with(b"\n")
            || serde_json::from_slice::<crate::BackendRequest>(&line.0)
                .ok()
                .is_none_or(|r| r.operation != dure_app::app_sign_in::server::OPERATION)
            || prove()? != peer
        {
            return Err(invalid());
        }
        stream.write_all(&line.0).await?;
        drop(line);
        return relay_gateway_watching(stream, input, output, platform::output_closed()).await;
    }
    output.write_all(SERVER_READY).await?;
    output.flush().await?;
    let mut input = std::fs::File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let request = tokio::task::spawn_blocking(move || {
        let mut bytes = WipedBytes(vec![0; SERVER_FRAME]);
        io::Read::read_exact(&mut input, &mut bytes.0)?;
        io::Result::Ok(bytes)
    })
    .await
    .map_err(|_| invalid())??;
    if prove()? != peer || request.0.iter().position(|&b| b == b'\n') != Some(SERVER_FRAME - 1) {
        return Err(invalid());
    }
    stream.write_all(&request.0).await?;
    drop(request);
    // Single-request backends terminate the answer with EOF. Only a
    // persistent connection gets newline-delimited answers.
    let mut reply = WipedBytes(vec![b' '; SERVER_FRAME + 1]);
    let mut read = 0;
    loop {
        let n = stream.read(&mut reply.0[read..]).await?;
        if n == 0 {
            break;
        }
        read += n;
        if read > SERVER_FRAME {
            return Err(invalid());
        }
    }
    if read == 0 {
        return Err(invalid());
    }
    output.write_all(&reply.0[..SERVER_FRAME]).await?;
    output.flush().await?;
    Ok(())
}
