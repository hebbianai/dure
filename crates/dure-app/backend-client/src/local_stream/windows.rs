//! The named pipe behind [`LocalStream`](super::LocalStream), with the shape
//! of tokio's Unix socket.
//!
//! A pipe has no half-close: the other end can count on reading the end only
//! once this one is dropped. Shutting a stream down waits until the system has
//! taken all that was written, which then reaches the other end also when this
//! process ends. Unlike a Unix socket's it can wait for the other end to read,
//! so it belongs under the caller's limit, and it fails when that one has left.

use std::io;
use std::os::windows::io::{AsRawHandle as _, IntoRawHandle as _};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use hmux_local_platform::local_peer_identity::{
    KernelPeerCredential, PeerIdentityError, verify_named_pipe_same_user,
    verify_named_pipe_server_same_user,
};
use hmux_local_platform::transport::windows_named_pipe::{
    create_server_end, is_pipe_busy, open_client_end,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer};
use tokio::sync::Mutex;

use super::PeerRefused;

/// How long a client waits before it asks again for a pipe whose ends are all
/// taken. The listener makes the next end as it accepts one.
const BUSY_WAIT: Duration = Duration::from_millis(5);

/// One end of a connection.
#[derive(Debug)]
pub struct LocalStream(End);

#[derive(Debug)]
enum End {
    Client(NamedPipeClient),
    Server(NamedPipeServer),
}

impl LocalStream {
    /// Connects to the pipe at `address` (`\\.\pipe\…`). Who serves it is not
    /// checked yet: see [`serves_this_account`](super::serves_this_account).
    ///
    /// Waits as long as every end is taken, so the caller sets the limit.
    ///
    /// # Errors
    /// `NotFound` when nothing serves the address, `PermissionDenied` when it
    /// is another account's.
    pub async fn connect(address: impl AsRef<Path>) -> io::Result<Self> {
        let handle = loop {
            match open_client_end(address.as_ref()) {
                Err(error) if is_pipe_busy(&error) => tokio::time::sleep(BUSY_WAIT).await,
                opened => break opened?,
            }
        };
        // SAFETY: the handle is an owned, overlapped client end of a pipe, and
        // tokio takes it over.
        unsafe { NamedPipeClient::from_raw_handle(handle.into_raw_handle()) }
            .map(|end| Self(End::Client(end)))
    }

    pub(super) fn verify_server(&self) -> Result<(), PeerRefused> {
        match &self.0 {
            End::Client(end) => taken(verify_named_pipe_server_same_user(end.as_raw_handle())),
            End::Server(_) => Err(PeerRefused::OtherAccount),
        }
    }

    pub(super) fn verify_client(&self) -> Result<(), PeerRefused> {
        match &self.0 {
            End::Server(end) => taken(verify_named_pipe_same_user(end.as_raw_handle())),
            End::Client(_) => Err(PeerRefused::OtherAccount),
        }
    }
}

fn taken(peer: Result<KernelPeerCredential, PeerIdentityError>) -> Result<(), PeerRefused> {
    match peer {
        Ok(_) => Ok(()),
        Err(PeerIdentityError::SecurityPostureMismatch) => Err(PeerRefused::OtherRights),
        Err(PeerIdentityError::IdentityMismatch { .. }) => Err(PeerRefused::OtherAccount),
        Err(_) => Err(PeerRefused::Unknown),
    }
}

impl AsyncRead for LocalStream {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match &mut self.get_mut().0 {
            End::Client(end) => Pin::new(end).poll_read(context, buffer),
            End::Server(end) => Pin::new(end).poll_read(context, buffer),
        }
    }
}

impl AsyncWrite for LocalStream {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        match &mut self.get_mut().0 {
            End::Client(end) => Pin::new(end).poll_write(context, bytes),
            End::Server(end) => Pin::new(end).poll_write(context, bytes),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.get_mut().0 {
            End::Client(end) => Pin::new(end).poll_flush(context),
            End::Server(end) => Pin::new(end).poll_flush(context),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        // A write is taken before it is done, and flushing doesn't wait for
        // it. The next write does, also one of nothing.
        self.poll_write(context, &[]).map_ok(|_| ())
    }
}

/// Serves an address, and holds its name as long as it lives. The end for the
/// next client is made before the last one is handed out, so the name is never
/// free in between.
#[derive(Debug)]
pub struct LocalListener {
    address: PathBuf,
    next: Mutex<NamedPipeServer>,
}

impl LocalListener {
    /// Takes `address`, which nothing may serve yet.
    ///
    /// # Errors
    /// `PermissionDenied` when something does, whoever it is.
    pub fn bind(address: impl AsRef<Path>) -> io::Result<Self> {
        let address = address.as_ref().to_path_buf();
        Ok(Self {
            next: Mutex::new(server_end(&address, true)?),
            address,
        })
    }

    /// The next client. The second value stands where a Unix socket has the
    /// client's address.
    ///
    /// # Errors
    /// When no further end can be made. The client keeps waiting, and the next
    /// call takes it. One that left before it was accepted is handed out too,
    /// and reads as ended.
    pub async fn accept(&self) -> io::Result<(LocalStream, ())> {
        let mut next = self.next.lock().await;
        next.connect().await?;
        let further = server_end(&self.address, false)?;
        let accepted = std::mem::replace(&mut *next, further);
        Ok((LocalStream(End::Server(accepted)), ()))
    }
}

fn server_end(address: &Path, first: bool) -> io::Result<NamedPipeServer> {
    let handle = create_server_end(address, first)?;
    // SAFETY: the handle is an owned, overlapped server end of a pipe, and
    // tokio takes it over.
    unsafe { NamedPipeServer::from_raw_handle(handle.into_raw_handle()) }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::super::{comes_from_this_account, serves_this_account};
    use super::*;

    fn address() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        format!(r"\\.\pipe\dure-test-{}-{next}", std::process::id()).into()
    }

    #[tokio::test]
    async fn both_ends_know_each_other_and_read_to_the_end() {
        let address = address();
        let listener = LocalListener::bind(&address).unwrap();
        let sent = vec![7_u8; 1 << 20];
        let client = async {
            let mut stream = LocalStream::connect(&address).await.unwrap();
            assert_eq!(serves_this_account(&stream), Ok(()));
            stream.write_all(b"request\n").await.unwrap();
            let mut received = Vec::new();
            stream.read_to_end(&mut received).await.unwrap();
            received
        };
        let server = async {
            let (mut stream, ()) = listener.accept().await.unwrap();
            let mut request = [0_u8; 8];
            stream.read_exact(&mut request).await.unwrap();
            assert_eq!(&request, b"request\n");
            assert_eq!(comes_from_this_account(&stream), Ok(()));
            stream.write_all(&sent).await.unwrap();
            stream.shutdown().await.unwrap();
        };
        let (received, ()) = tokio::join!(client, server);
        assert_eq!(received, sent);
    }

    #[tokio::test]
    async fn shutting_down_waits_until_all_of_it_is_taken() {
        let address = address();
        let listener = LocalListener::bind(&address).unwrap();
        let sent = vec![7_u8; 1 << 20];
        let mut client = LocalStream::connect(&address).await.unwrap();
        let (mut server, ()) = listener.accept().await.unwrap();
        // More than the pipe holds, in one write that is still under way.
        let mut taken = 0;
        while let Ok(Ok(more)) =
            tokio::time::timeout(Duration::from_millis(200), server.write(&sent[taken..])).await
        {
            taken += more;
        }
        let early = tokio::time::timeout(Duration::from_millis(200), server.shutdown()).await;
        assert!(early.is_err(), "{taken} bytes are not read yet");
        let mut received = vec![0; taken];
        let (ended, read) = tokio::join!(server.shutdown(), client.read_exact(&mut received));
        ended.unwrap();
        read.unwrap();
        drop(server);
        assert_eq!(received, sent[..taken]);
    }

    #[tokio::test]
    async fn many_clients_at_once_are_each_served() {
        let address = address();
        let listener = LocalListener::bind(&address).unwrap();
        let clients = (0..20_u8).map(|number| {
            let address = address.clone();
            tokio::spawn(async move {
                let mut stream = LocalStream::connect(&address).await.unwrap();
                stream.write_all(&[number]).await.unwrap();
                stream.read_u8().await.unwrap()
            })
        });
        let clients: Vec<_> = clients.collect();
        for _ in 0..20 {
            let (mut stream, ()) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let number = stream.read_u8().await.unwrap();
                stream.write_all(&[number]).await.unwrap();
                // Held until the client has read its answer and left.
                let _ = stream.read_u8().await;
            });
        }
        for (number, client) in clients.into_iter().enumerate() {
            assert_eq!(usize::from(client.await.unwrap()), number);
        }
    }

    #[tokio::test]
    async fn a_client_that_left_before_it_was_accepted_stops_nothing() {
        let address = address();
        let listener = LocalListener::bind(&address).unwrap();
        drop(LocalStream::connect(&address).await.unwrap());
        let client = async {
            let mut stream = LocalStream::connect(&address).await.unwrap();
            stream.write_all(&[1]).await.unwrap();
            stream
        };
        let server = async {
            loop {
                let (mut stream, ()) = listener.accept().await.unwrap();
                if stream.read_u8().await.is_ok_and(|byte| byte == 1) {
                    return;
                }
            }
        };
        tokio::join!(client, server);
    }

    #[tokio::test]
    async fn an_address_has_one_listener_and_is_free_after_it() {
        let address = address();
        let missing = LocalStream::connect(&address).await.unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        let listener = LocalListener::bind(&address).unwrap();
        let taken = LocalListener::bind(&address).unwrap_err();
        assert_eq!(taken.kind(), io::ErrorKind::PermissionDenied);
        drop(listener);
        LocalListener::bind(&address).unwrap();
    }
}
