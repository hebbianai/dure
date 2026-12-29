#[cfg(unix)]
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use dure_backend_client::local_stream::LocalStream;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

use crate::ControlPlaneError;
#[cfg(unix)]
use crate::output::output_peer_closed;
use crate::relay::relay_gateway_watching;
use crate::request_deadlines::{
    OUTBOX_READ_WAIT, REQUEST_DEADLINE, REQUEST_IO_TIMEOUT, WORKFLOW_REQUEST_DEADLINE,
};

async fn relay_gateway<R, W>(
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

const REQUEST: &[u8] = b"request\n";
const RESPONSE: &[u8] = b"response\n";

/// A backend that answers only `delay` after the gateway sent its request.
async fn answer_after(
    mut backend: dure_backend_client::local_stream::LocalStream,
    delay: Duration,
) -> Vec<u8> {
    // A named pipe has no half-close. Read the request before replying so
    // the gateway can finish its upload without closing the connection.
    let mut request = vec![0; REQUEST.len()];
    backend.read_exact(&mut request).await.unwrap();
    tokio::time::sleep(delay).await;
    // A gateway that already gave up has closed its end; the relay result
    // is what the test asserts.
    let _ = backend.write_all(RESPONSE).await;
    let _ = backend.shutdown().await;
    #[cfg(unix)]
    let _ = backend.read_to_end(&mut request).await;
    request
}

#[tokio::test(start_paused = true)]
async fn the_gateway_relays_a_journaled_response_slower_than_the_default_deadline() {
    // agent_spawn.apply may answer up to the workflow deadline; the remote
    // host's Run keeps starting either way, so the caller must see its answer.
    let slow = REQUEST_DEADLINE + REQUEST_IO_TIMEOUT + Duration::from_secs(10);
    assert!(slow < WORKFLOW_REQUEST_DEADLINE);
    let (gateway, backend) = crate::fixture_stream::pair().await;
    let mut output = Vec::new();

    let (relayed, request) = tokio::join!(
        relay_gateway(gateway, REQUEST, &mut output),
        answer_after(backend, slow),
    );

    relayed.expect("the gateway must wait for a journaled response");
    assert_eq!(request, REQUEST);
    assert_eq!(output, RESPONSE);
}

/// A request, and more input once the backend has answered and hung up.
struct LateInput {
    request: &'static [u8],
    answered: Option<tokio::sync::oneshot::Receiver<()>>,
}

impl tokio::io::AsyncRead for LateInput {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if !self.request.is_empty() {
            buffer.put_slice(std::mem::take(&mut self.request));
            return Poll::Ready(Ok(()));
        }
        if let Some(answered) = &mut self.answered {
            std::task::ready!(Pin::new(answered).poll(context)).unwrap();
            self.answered = None;
            buffer.put_slice(b"rest\n");
        }
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn an_answer_counts_although_the_rest_of_the_input_finds_nobody() {
    let (gateway, mut backend) = crate::fixture_stream::pair().await;
    let (tell, answered) = tokio::sync::oneshot::channel();
    let input = LateInput {
        request: REQUEST,
        answered: Some(answered),
    };
    // Slow enough to take the answer after the input failed.
    let (output, mut client) = tokio::io::duplex(1);

    let (relayed, (), read) = tokio::join!(
        relay_gateway(gateway, input, output),
        async {
            let mut request = [0; REQUEST.len()];
            backend.read_exact(&mut request).await.unwrap();
            backend.write_all(RESPONSE).await.unwrap();
            backend.shutdown().await.unwrap();
            drop(backend);
            tell.send(()).unwrap();
        },
        async {
            let mut read = Vec::new();
            client.read_to_end(&mut read).await.unwrap();
            read
        },
    );

    assert_eq!(read, RESPONSE);
    relayed.expect("the backend answered");
}

/// A program that is just being started can hold the backend's end open for a
/// moment. The rest of the input then arrives, and stays unread.
#[cfg(unix)]
#[tokio::test]
async fn an_answer_counts_although_the_backend_hangs_up_with_input_unread() {
    let (gateway, backend) = std::os::unix::net::UnixStream::pair().unwrap();
    gateway.set_nonblocking(true).unwrap();
    backend.set_nonblocking(true).unwrap();
    let gateway = tokio::net::UnixStream::from_std(gateway).unwrap();
    let held = backend.try_clone().unwrap();
    let mut backend = tokio::net::UnixStream::from_std(backend).unwrap();
    let (tell, answered) = tokio::sync::oneshot::channel();
    let input = LateInput {
        request: REQUEST,
        answered: Some(answered),
    };
    let mut output = Vec::new();

    let (relayed, ()) = tokio::join!(relay_gateway(gateway, input, &mut output), async {
        let mut request = [0; REQUEST.len()];
        backend.read_exact(&mut request).await.unwrap();
        backend.write_all(RESPONSE).await.unwrap();
        // Watched from here on, so that only the rest counts as new input.
        let held = tokio::net::UnixStream::from_std(held).unwrap();
        drop(backend);
        tell.send(()).unwrap();
        held.readable().await.unwrap();
        drop(held);
    });

    assert_eq!(output, RESPONSE);
    relayed.expect("the backend answered");
}

#[tokio::test(start_paused = true)]
async fn the_gateway_still_gives_up_on_a_backend_that_never_answers() {
    let (gateway, mut backend) = crate::fixture_stream::pair().await;
    let started = tokio::time::Instant::now();

    let mut request = [0; REQUEST.len()];
    let (relayed, received) = tokio::join!(
        relay_gateway(gateway, REQUEST, Vec::new()),
        backend.read_exact(&mut request),
    );
    received.unwrap();
    assert_eq!(request.as_slice(), REQUEST);

    assert!(matches!(
        relayed,
        Err(ControlPlaneError::Invalid("gateway response timed out"))
    ));
    let waited = started.elapsed();
    let bound = WORKFLOW_REQUEST_DEADLINE + REQUEST_IO_TIMEOUT;
    assert!(
        waited >= bound && waited < bound + Duration::from_secs(1),
        "{waited:?}"
    );
}

/// A computer's outbox read may wait 25 s before it answers; the gateway
/// relays an answer that comes at the read's whole response deadline.
#[tokio::test(start_paused = true)]
async fn the_gateway_relays_an_outbox_read_that_waits_its_whole_deadline() {
    let read = REQUEST_DEADLINE + OUTBOX_READ_WAIT;
    assert_eq!(read, Duration::from_secs(45));
    let (gateway, backend) = crate::fixture_stream::pair().await;
    let mut output = Vec::new();

    let (relayed, request) = tokio::join!(
        relay_gateway(gateway, REQUEST, &mut output),
        answer_after(backend, read + REQUEST_IO_TIMEOUT),
    );

    relayed.expect("the gateway must wait for a held outbox read");
    assert_eq!(request, REQUEST);
    assert_eq!(output, RESPONSE);
}

#[cfg(unix)]
fn pipe_pair() -> (std::fs::File, std::fs::File) {
    use std::os::fd::FromRawFd;
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: The buffer has space for both descriptors.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    // SAFETY: A successful pipe call gave us sole ownership of both descriptors.
    unsafe {
        (
            std::fs::File::from_raw_fd(fds[0]),
            std::fs::File::from_raw_fd(fds[1]),
        )
    }
}

/// When a remote client disconnects (`sshd` closes the gateway's stdout pipe)
/// while a slow backend operation like `storage.inspect` is still running,
/// the gateway exits promptly and closes its backend socket so the scan ends.
#[cfg(unix)]
#[tokio::test]
async fn the_gateway_ends_and_closes_its_backend_socket_when_its_stdout_pipe_reader_leaves() {
    use std::os::fd::AsRawFd;

    let (gateway, mut backend) = tokio::net::UnixStream::pair().unwrap();
    let (client_read, gateway_write) = pipe_pair();
    let stdout_fd = gateway_write.as_raw_fd();
    let gateway_out = tokio::fs::File::from_std(gateway_write);

    let relay = tokio::spawn(async move {
        relay_gateway_watching(gateway, REQUEST, gateway_out, output_peer_closed(stdout_fd)).await
    });

    // Backend receives the full request and begins a slow scan without writing yet.
    let mut received = Vec::new();
    backend.read_to_end(&mut received).await.unwrap();
    assert_eq!(received, REQUEST);

    // Client disconnects (e.g. Ctrl-C on `dure storage --backend <ssh>`).
    drop(client_read);

    let result = tokio::time::timeout(Duration::from_secs(2), relay)
        .await
        .expect("gateway should exit promptly once its stdout reader is gone")
        .unwrap();
    assert!(matches!(
        result,
        Err(ControlPlaneError::Io(ref error)) if error.kind() == io::ErrorKind::BrokenPipe
    ));

    // Closing the gateway's backend socket tells the backend that the client left.
    let mut byte = [0_u8; 1];
    let peer_closed = tokio::time::timeout(Duration::from_secs(2), async {
        // Writing to the closed peer socket fails with BrokenPipe / EPIPE.
        loop {
            match backend.write(b"x").await {
                Err(_) => return true,
                Ok(0) => return true,
                Ok(_) => {
                    if backend.read(&mut byte).await.ok() == Some(0) {
                        return true;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        }
    })
    .await
    .expect("backend should observe the closed gateway socket");
    assert!(peer_closed);
}

#[cfg(unix)]
#[tokio::test]
async fn the_gateway_ends_when_its_stdout_socket_peer_leaves_and_keeps_serving_open_pipes() {
    use std::os::fd::AsRawFd;

    // Socket-backed stdout (as some sshd setups use): peer close ends the gateway.
    let (gateway, mut backend) = tokio::net::UnixStream::pair().unwrap();
    let (client_read, gateway_out) = tokio::net::UnixStream::pair().unwrap();
    let stdout_fd = gateway_out.as_raw_fd();
    let relay = tokio::spawn(async move {
        relay_gateway_watching(gateway, REQUEST, gateway_out, output_peer_closed(stdout_fd)).await
    });
    let mut received = Vec::new();
    backend.read_to_end(&mut received).await.unwrap();
    assert_eq!(received, REQUEST);
    drop(client_read);
    let result = tokio::time::timeout(Duration::from_secs(2), relay)
        .await
        .expect("gateway should exit promptly once its stdout socket peer is gone")
        .unwrap();
    assert!(matches!(
        result,
        Err(ControlPlaneError::Io(ref error)) if error.kind() == io::ErrorKind::BrokenPipe
    ));

    // Open stdout pipe: a response arriving after several poll intervals succeeds.
    let (gateway, backend) = tokio::net::UnixStream::pair().unwrap();
    let (client_read, gateway_write) = pipe_pair();
    let stdout_fd = gateway_write.as_raw_fd();
    let gateway_out = tokio::fs::File::from_std(gateway_write);
    let (relayed, request) = tokio::join!(
        relay_gateway_watching(gateway, REQUEST, gateway_out, output_peer_closed(stdout_fd)),
        answer_after(backend, Duration::from_millis(250)),
    );
    relayed.expect("gateway must relay normally while stdout reader stays open");
    assert_eq!(request, REQUEST);
    let mut got = Vec::new();
    std::io::Read::read_to_end(&mut &client_read, &mut got).unwrap();
    assert_eq!(got, RESPONSE);
}
