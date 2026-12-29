use std::io;

use dure_backend_client::local_stream::LocalStream;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::time::timeout;

use crate::{
    ControlPlaneError,
    request_deadlines::{
        REQUEST_DEADLINE, REQUEST_IO_TIMEOUT, WORKFLOW_REQUEST_DEADLINE, longest_response_deadline,
    },
};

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
        longest_response_deadline(REQUEST_DEADLINE, WORKFLOW_REQUEST_DEADLINE) + REQUEST_IO_TIMEOUT;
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
