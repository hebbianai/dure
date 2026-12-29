//! An `AF_UNIX` socket for a program that can't use a pipe. The folder that
//! holds it keeps other accounts out, and each end asks the system which
//! process the other one is.
//!
//! Tokio has no type for it on Windows. Its TCP stream waits for any socket of
//! the system, so it is one here; nothing about TCP is asked of it.

use std::io;
use std::os::windows::io::AsSocket as _;
use std::path::Path;
use std::time::SystemTime;

use hmux_local_platform::local_peer_identity::{UnixSocketPeer, verify_unix_socket_same_user};
use socket2::{Domain, SockAddr, SockRef, Socket, Type};
use tokio::io::Interest;
use tokio::net::TcpStream;

use super::{End, LocalStream, refused};
use crate::local_stream::PeerRefused;

/// How many clients may wait to be accepted.
const WAITING: i32 = 64;

#[derive(Debug)]
pub(super) struct SocketStream {
    pub(super) stream: TcpStream,
    /// A time at which the connection was there.
    connected: SystemTime,
}

impl SocketStream {
    /// Taken over right after it connected or was accepted. An accepted client
    /// may have waited in the line before, and a process that started in that
    /// time would pass too; the socket's folder keeps strangers out.
    fn of(socket: Socket) -> io::Result<Self> {
        let connected = SystemTime::now();
        socket.set_nonblocking(true)?;
        Ok(Self {
            stream: TcpStream::from_std(socket.into())?,
            connected,
        })
    }

    pub(super) fn peer(&self) -> Result<UnixSocketPeer, PeerRefused> {
        verify_unix_socket_same_user(self.stream.as_socket(), self.connected).map_err(refused)
    }
}

impl LocalStream {
    /// Connects to the socket at `path`, 107 bytes at most. Who serves it is
    /// not checked yet: see [`LocalStream::socket_peer`].
    ///
    /// # Errors
    /// When nothing serves it, or `path` is too long.
    pub async fn connect_socket(path: impl AsRef<Path>) -> io::Result<Self> {
        let address = SockAddr::unix(path)?;
        let connect = move || {
            let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
            socket.connect(&address).map(|()| socket)
        };
        let socket = tokio::task::spawn_blocking(connect)
            .await
            .map_err(io::Error::other)??;
        SocketStream::of(socket).map(|socket| Self::of(End::Socket(socket)))
    }

    /// The process at the other end of a socket, which belongs to this account
    /// and has all of its rights. Asked before anything is read from it or
    /// written to it.
    ///
    /// # Errors
    /// When it doesn't, or this is a pipe.
    pub fn socket_peer(&self) -> Result<UnixSocketPeer, PeerRefused> {
        match &self.end {
            End::Socket(socket) => socket.peer(),
            End::Client(_) | End::Server(_) => Err(PeerRefused::Unknown),
        }
    }
}

/// Serves a socket.
#[derive(Debug)]
pub(super) struct SocketListener(TcpStream);

impl SocketListener {
    pub(super) fn bind(path: &Path) -> io::Result<Self> {
        let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
        socket.bind(&SockAddr::unix(path)?)?;
        socket.listen(WAITING)?;
        socket.set_nonblocking(true)?;
        TcpStream::from_std(socket.into()).map(Self)
    }

    pub(super) async fn accept(&self) -> io::Result<LocalStream> {
        let accept = || SockRef::from(&self.0).accept();
        let (socket, _) = self.0.async_io(Interest::READABLE, accept).await?;
        SocketStream::of(socket).map(|socket| LocalStream::of(End::Socket(socket)))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::super::LocalListener;
    use super::*;
    use crate::local_stream::connect_to_own;

    struct Served {
        path: PathBuf,
        listener: LocalListener,
        _folder: tempfile::TempDir,
    }

    fn served(name: &str) -> Served {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(name);
        Served {
            listener: LocalListener::bind_socket(&path).unwrap(),
            path,
            _folder: folder,
        }
    }

    #[tokio::test]
    async fn both_ends_know_each_other_before_a_word_and_read_to_the_end() {
        // An account's name can be written in any language.
        let served = served("소켓");
        let sent = vec![7_u8; 1 << 20];
        let client = async {
            let mut stream = LocalStream::connect_socket(&served.path).await.unwrap();
            stream.socket_peer().unwrap();
            stream.write_all(b"request\n").await.unwrap();
            let mut received = Vec::new();
            stream.read_to_end(&mut received).await.unwrap();
            received
        };
        let server = async {
            let accepted = served.listener.accept().await.unwrap();
            let mut stream = accepted.check().await.unwrap();
            let mut request = [0_u8; 8];
            stream.read_exact(&mut request).await.unwrap();
            assert_eq!(&request, b"request\n");
            stream.write_all(&sent).await.unwrap();
            stream.shutdown().await.unwrap();
        };
        let (received, ()) = tokio::join!(client, server);
        assert_eq!(received, sent);
    }

    #[tokio::test]
    async fn a_silent_client_is_known_and_one_that_left_stops_nothing() {
        let served = served("s");
        let silent = LocalStream::connect_socket(&served.path).await.unwrap();
        let accepted = served.listener.accept().await.unwrap();
        accepted.check().await.unwrap();
        drop(silent);
        drop(LocalStream::connect_socket(&served.path).await.unwrap());
        let mut client = LocalStream::connect_socket(&served.path).await.unwrap();
        client.write_all(&[1]).await.unwrap();
        loop {
            let accepted = served.listener.accept().await.unwrap();
            let Ok(mut stream) = accepted.check().await else {
                continue;
            };
            if stream.read_u8().await.is_ok_and(|byte| byte == 1) {
                return;
            }
        }
    }

    #[tokio::test]
    async fn a_connection_from_before_the_process_started_is_not_its_own() {
        let served = served("s");
        let mut client = LocalStream::connect_socket(&served.path).await.unwrap();
        let End::Socket(socket) = &mut client.end else {
            unreachable!()
        };
        socket.connected = SystemTime::UNIX_EPOCH;
        assert_eq!(client.socket_peer().err(), Some(PeerRefused::Unknown));
    }

    #[tokio::test]
    async fn a_path_is_never_taken_twice_or_cut_and_a_socket_is_no_pipe() {
        let served = served("s");
        assert!(LocalListener::bind_socket(&served.path).is_err());
        assert!(connect_to_own(&served.path).await.is_err());
        let long = served.path.with_file_name("s".repeat(108));
        let refused = LocalListener::bind_socket(&long).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::InvalidInput);
        let refused = LocalStream::connect_socket(&long).await.unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::InvalidInput);
    }
}
