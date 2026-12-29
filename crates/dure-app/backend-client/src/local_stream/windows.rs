//! The named pipe behind [`LocalStream`](super::LocalStream), with the shape
//! of tokio's Unix socket. For a program that can't use a pipe there is
//! [`socket`].
//!
//! A pipe has no half-close: the other end can count on reading the end only
//! once this one is dropped. Shutting a stream down waits until the system has
//! taken all that was written, which then reaches the other end also when this
//! process ends. Unlike a Unix socket's it can wait for the other end to read,
//! so it belongs under the caller's limit, and it fails when that one has left.

use std::io;
use std::os::windows::io::{AsHandle as _, AsRawHandle as _, IntoRawHandle as _};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use hmux_local_platform::local_peer_identity::{
    KernelPeerCredential, PeerIdentityError, named_pipe_client_is_restricted,
    verify_named_pipe_same_user, verify_named_pipe_server_same_user,
};
use hmux_local_platform::transport::windows_named_pipe::{
    create_server_end, is_pipe_busy, open_client_end, other_end_left as left,
};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, ReadBuf, ReadHalf, WriteHalf};
use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer};
use tokio::sync::Mutex;

use super::{PeerRefused, UncheckedStream};

mod socket;

use socket::{SocketListener, SocketStream};

/// How long a client waits before it asks again for a pipe whose ends are all
/// taken. The listener makes the next end as it accepts one.
const BUSY_WAIT: Duration = Duration::from_millis(5);
/// How long it asks. A backend makes the next end at once unless it serves as
/// many connections as it can, and one that hangs never does.
const BUSY_LIMIT: Duration = Duration::from_secs(3);

/// How the name of every pipe that a backend serves begins.
pub const BACKEND_PIPES: &str = r"\\.\pipe\dure-";

/// Whether `address` can be a pipe of a backend, by its name alone: 32
/// lower-case hex characters follow the beginning.
#[must_use]
pub fn is_pipe_of_a_backend(address: &Path) -> bool {
    address
        .to_str()
        .and_then(|address| address.strip_prefix(BACKEND_PIPES))
        .is_some_and(|name| {
            name.len() == 32
                && name
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// One end of a connection.
#[derive(Debug)]
pub struct LocalStream {
    end: End,
    /// Read to learn who the client is, and not given out yet.
    first: Option<u8>,
}

#[derive(Debug)]
enum End {
    Client(NamedPipeClient),
    Server(NamedPipeServer),
    Socket(SocketStream),
}

impl LocalStream {
    /// Connects to the pipe at `address` (`\\.\pipe\…`). Who serves it is not
    /// checked yet: see [`serves_this_account`](super::serves_this_account).
    ///
    /// # Errors
    /// `NotFound` when nothing serves the address, `PermissionDenied` when it
    /// is another account's, `ConnectionRefused` when every end stays taken,
    /// as a socket says whose queue is full.
    pub async fn connect(address: impl AsRef<Path>) -> io::Result<Self> {
        let asked = Instant::now();
        let handle = loop {
            match open_client_end(address.as_ref()) {
                Err(error) if is_pipe_busy(&error) => {
                    if asked.elapsed() >= BUSY_LIMIT {
                        return Err(io::Error::new(io::ErrorKind::ConnectionRefused, error));
                    }
                    tokio::time::sleep(BUSY_WAIT).await;
                }
                opened => break opened?,
            }
        };
        // SAFETY: the handle is an owned, overlapped client end of a pipe, and
        // tokio takes it over.
        unsafe { NamedPipeClient::from_raw_handle(handle.into_raw_handle()) }
            .map(|end| Self::of(End::Client(end)))
    }

    fn of(end: End) -> Self {
        Self { end, first: None }
    }

    /// Waits until the client can be asked for: a pipe names it only once
    /// something was read from it.
    pub(super) async fn wait_until_named(&mut self) -> io::Result<()> {
        if self.first.is_none() && !matches!(self.end, End::Socket(_)) {
            self.first = Some(self.read_u8().await?);
        }
        Ok(())
    }

    /// The two directions, each for a task of its own. The stream closes once
    /// both are dropped.
    #[must_use]
    pub fn into_split(self) -> (LocalReadHalf, LocalWriteHalf) {
        tokio::io::split(self)
    }

    pub(super) fn verify_server(&self) -> Result<(), PeerRefused> {
        match &self.end {
            End::Client(end) => taken(verify_named_pipe_server_same_user(end.as_raw_handle())),
            End::Server(_) => Err(PeerRefused::OtherAccount),
            End::Socket(socket) => socket.peer().map(drop),
        }
    }

    pub(super) fn verify_client(&self) -> Result<(), PeerRefused> {
        match &self.end {
            End::Server(end) => taken(verify_named_pipe_same_user(end.as_raw_handle())),
            End::Client(_) => Err(PeerRefused::OtherAccount),
            End::Socket(socket) => socket.peer().map(drop),
        }
    }
}

fn taken(peer: Result<KernelPeerCredential, PeerIdentityError>) -> Result<(), PeerRefused> {
    peer.map(drop).map_err(refused)
}

fn refused(error: PeerIdentityError) -> PeerRefused {
    match error {
        PeerIdentityError::SecurityPostureMismatch => PeerRefused::OtherRights,
        PeerIdentityError::IdentityMismatch { .. } => PeerRefused::OtherAccount,
        _ => PeerRefused::Unknown,
    }
}

impl AsyncRead for LocalStream {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let stream = self.get_mut();
        if buffer.remaining() > 0
            && let Some(first) = stream.first.take()
        {
            buffer.put_slice(&[first]);
            return Poll::Ready(Ok(()));
        }
        match &mut stream.end {
            End::Client(end) => Pin::new(end).poll_read(context, buffer),
            End::Server(end) => Pin::new(end).poll_read(context, buffer),
            End::Socket(socket) => Pin::new(&mut socket.stream).poll_read(context, buffer),
        }
    }
}

impl AsyncWrite for LocalStream {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        match &mut self.get_mut().end {
            End::Client(end) => Pin::new(end).poll_write(context, bytes),
            End::Server(end) => Pin::new(end).poll_write(context, bytes),
            End::Socket(socket) => Pin::new(&mut socket.stream).poll_write(context, bytes),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.get_mut().end {
            End::Client(end) => Pin::new(end).poll_flush(context),
            End::Server(end) => Pin::new(end).poll_flush(context),
            End::Socket(socket) => Pin::new(&mut socket.stream).poll_flush(context),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let stream = self.get_mut();
        if let End::Socket(socket) = &mut stream.end {
            return Pin::new(&mut socket.stream).poll_shutdown(context);
        }
        // A write is taken before it is done, and flushing doesn't wait for
        // it. The next write does, also one of nothing.
        Pin::new(stream).poll_write(context, &[]).map_ok(|_| ())
    }
}

pub type LocalReadHalf = ReadHalf<LocalStream>;
pub type LocalWriteHalf = WriteHalf<LocalStream>;

// A pipe can't be looked into without a copy, so the bytes come one by one,
// from what tokio has read already.
pub async fn first_line(
    stream: &mut LocalStream,
    line: &mut Vec<u8>,
    limit: usize,
) -> io::Result<()> {
    let mut byte = [0_u8];
    while line.len() < limit && stream.read(&mut byte).await? == 1 {
        line.push(byte[0]);
        if byte == *b"\n" {
            break;
        }
    }
    Ok(())
}

pub async fn other_end_left(stream: &LocalStream) -> bool {
    left(match &stream.end {
        End::Client(end) => end.as_handle(),
        End::Server(end) => end.as_handle(),
        // A socket can't be looked into here; its next read tells.
        End::Socket(_) => return false,
    })
}

pub fn nothing_waits(stream: &LocalStream) -> bool {
    let mut byte = [0_u8];
    let read = match &stream.end {
        End::Client(end) => end.try_read(&mut byte),
        End::Server(end) => end.try_read(&mut byte),
        // A socket can't be looked into here.
        End::Socket(_) => return false,
    };
    stream.first.is_none() && read.is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock)
}

/// Serves an address, and holds its name as long as it lives. The end for the
/// next client is made before the last one is handed out, so the name is never
/// free in between.
#[derive(Debug)]
pub struct LocalListener(Listener);

#[derive(Debug)]
enum Listener {
    Pipe {
        address: PathBuf,
        next: Mutex<NamedPipeServer>,
    },
    Socket(SocketListener),
}

impl LocalListener {
    /// Takes `address`, which nothing may serve yet.
    ///
    /// # Errors
    /// `PermissionDenied` when something does, whoever it is.
    pub fn bind(address: impl AsRef<Path>) -> io::Result<Self> {
        let address = address.as_ref().to_path_buf();
        Ok(Self(Listener::Pipe {
            next: Mutex::new(server_end(&address, true)?),
            address,
        }))
    }

    /// Serves a socket at `path`, where nothing may be yet, for a program that
    /// can't use a pipe. The folder has to keep other accounts out.
    ///
    /// # Errors
    /// When something is there, or `path` is longer than 107 bytes.
    pub fn bind_socket(path: impl AsRef<Path>) -> io::Result<Self> {
        SocketListener::bind(path.as_ref()).map(|socket| Self(Listener::Socket(socket)))
    }

    /// The next client.
    ///
    /// # Errors
    /// When no further end can be made. The client keeps waiting, and the next
    /// call takes it. One that left before it was accepted is handed out too,
    /// and reads as ended.
    pub async fn accept(&self) -> io::Result<UncheckedStream> {
        let (address, next) = match &self.0 {
            Listener::Pipe { address, next } => (address, next),
            Listener::Socket(socket) => return socket.accept().await.map(Into::into),
        };
        let mut next = next.lock().await;
        loop {
            next.connect().await?;
            let further = server_end(address, false)?;
            let accepted = std::mem::replace(&mut *next, further);
            // Dure starts none of its programs as one, so nobody waits for its first byte.
            if !named_pipe_client_is_restricted(accepted.as_raw_handle()) {
                return Ok(LocalStream::of(End::Server(accepted)).into());
            }
            // However fast they come, the caller's other work goes on.
            tokio::task::yield_now().await;
        }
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
    use tokio::net::windows::named_pipe::ServerOptions;

    use super::super::{comes_from_this_account, serves_this_account};
    use super::*;

    fn address() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        format!(r"\\.\pipe\dure-test-{}-{next}", std::process::id()).into()
    }

    async fn accepted(listener: &LocalListener) -> LocalStream {
        listener.accept().await.unwrap().0
    }

    #[tokio::test]
    async fn the_other_end_is_there_until_it_closes() {
        let address = address();
        let listener = LocalListener::bind(&address).unwrap();
        let mut client = LocalStream::connect(&address).await.unwrap();
        let mut server = accepted(&listener).await;
        client.write_all(&[1]).await.unwrap();
        assert!(!other_end_left(&server).await);
        assert_eq!(server.read_u8().await.unwrap(), 1);
        assert!(!other_end_left(&server).await);
        drop(client);
        let left = async {
            while !other_end_left(&server).await {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), left)
            .await
            .unwrap();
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
            let mut stream = accepted(&listener).await;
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
        let mut server = accepted(&listener).await;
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
            let mut stream = accepted(&listener).await;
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
                let mut stream = accepted(&listener).await;
                if stream.read_u8().await.is_ok_and(|byte| byte == 1) {
                    return;
                }
            }
        };
        tokio::join!(client, server);
    }

    #[tokio::test]
    async fn a_pipe_whose_every_end_stays_taken_refuses() {
        let address = address();
        let _only = ServerOptions::new()
            .max_instances(1)
            .create(&address)
            .unwrap();
        let _taken = LocalStream::connect(&address).await.unwrap();
        let refused = LocalStream::connect(&address).await.unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);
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
