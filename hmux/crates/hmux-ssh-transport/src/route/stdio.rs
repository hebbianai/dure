//! A route joined to an SSH client's `ProxyCommand` pipes.
//!
//! OpenSSH runs a `ProxyCommand` with its standard input and output as the
//! connection: what the command reads is for the server, and what it writes
//! came from it. A [`Joint`] is the route's end of that: the started proxy of
//! a `ProxyJump` or `ProxyCommand` route, or a TCP connection to the address
//! a direct alias leads to. [`Joint::carry`] copies bytes both ways until
//! either side ends, so the SSH client still checks the endpoint's key and
//! logs in itself, under its own options, over whatever route the alias takes.
//!
//! The server speaks first, so a route that brings nothing from it in time is
//! over as much as one that closes: it stopped on the way, and the error names
//! the jump host it did not get past.
//!
//! A joint lives no longer than its client. When the client closes its side or
//! goes away, its input ends, and the route is closed and the proxy's whole
//! process group ended before `carry` returns. A [`Stopper`] ends it the same
//! way from another thread, for a caller that learns of its client's end
//! otherwise.

use super::proxy::nothing_came;
use super::{Destination, ProxyRoute, RouteProcess};
use crate::error::SshTransportError;
use crate::session::SshEndpoint;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

/// How much one copy moves at most.
const CHUNK_BYTES: usize = 32 * 1024;

/// How a carried connection ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Joined {
    /// The SSH client closed its side, or went away.
    ByClient,
    /// The route closed after the server had answered.
    ByServer,
}

/// A route, opened and ready to carry one connection.
pub struct Joint {
    wire: Wire,
    /// The proxy, kept running while the wire is used. Dropping it ends the
    /// proxy's process group.
    process: Option<RouteProcess>,
    /// Where the route goes, for a failure's message.
    target: String,
    /// Where each direction, and a [`Stopper`], says what happened.
    tell: mpsc::Sender<Event>,
    events: mpsc::Receiver<Event>,
}

/// Ends a joint's connection from another thread, as its client going away
/// would: [`Joint::carry`] then closes the route and ends its proxy.
pub struct Stopper {
    wire: Wire,
    tell: mpsc::Sender<Event>,
}

impl Stopper {
    pub fn stop(&self) {
        // Said before the wire wakes the other direction, so the end reads
        // as the client's.
        let _ = self.tell.send(Event::ClientEnded);
        self.wire.shutdown();
    }
}

impl Destination {
    /// Opens the route to the endpoint: starts its proxy, or dials the
    /// endpoint's address within `limit` where the alias takes none.
    pub fn join(&mut self, limit: Duration) -> Result<Joint, SshTransportError> {
        let target = target(&self.endpoint, self.route.as_ref());
        let (wire, process) = match self.open()? {
            Some(proxy) => {
                let (socket, process) = proxy.into_parts();
                (Wire::Unix(socket), Some(process))
            }
            None => (Wire::Tcp(dial(&self.endpoint, limit, &target)?), None),
        };
        Ok(Joint::new(wire, process, target))
    }
}

impl Joint {
    fn new(wire: Wire, process: Option<RouteProcess>, target: String) -> Self {
        let (tell, events) = mpsc::channel();
        Self {
            wire,
            process,
            target,
            tell,
            events,
        }
    }

    /// A handle that ends this joint's connection from another thread.
    pub fn stopper(&self) -> Result<Stopper, SshTransportError> {
        Ok(Stopper {
            wire: self.wire.try_clone().map_err(SshTransportError::runtime)?,
            tell: self.tell.clone(),
        })
    }

    /// Carries the client's bytes from `input` to the server, and the
    /// server's to `output`, until either side ends. The route is closed, and
    /// its proxy ended, before this returns.
    ///
    /// A route that closes before the server has said anything, or brings
    /// nothing from it within `limit`, never reached it, which is a failure: a
    /// hop that could not connect or log in, or a `ProxyCommand` that gave up.
    pub fn carry(
        self,
        input: impl Read + Send + 'static,
        output: impl Write + Send + 'static,
        limit: Duration,
    ) -> Result<Joined, SshTransportError> {
        let to_server = self.wire.try_clone().map_err(SshTransportError::runtime)?;
        let from_server = self.wire.try_clone().map_err(SshTransportError::runtime)?;
        let client = self.tell.clone();
        let server = self.tell;
        spawn("hmux-ssh-route-up", move || {
            // A write the route refuses is the route's end, which the other
            // direction reads.
            if send(input, to_server) {
                let _ = client.send(Event::ClientEnded);
            }
        })?;
        spawn("hmux-ssh-route-down", move || {
            let ended = receive(from_server, output, &server);
            let _ = server.send(ended);
        })?;
        // Every sender gone without a word: the threads ended, so did the
        // client.
        let first = match self.events.recv_timeout(limit) {
            Ok(event) => Some(event),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(Event::ClientEnded),
        };
        let joined = match first {
            Some(Event::ClientEnded) => Ok(Joined::ByClient),
            Some(Event::ServerAnswered) => Ok(match self.events.recv() {
                Ok(Event::RouteClosed | Event::ServerAnswered) => Joined::ByServer,
                Ok(Event::ClientEnded) | Err(_) => Joined::ByClient,
            }),
            Some(Event::RouteClosed) | None => {
                let waiting = first.is_none();
                // Read while the proxy is kept: its logs go with it.
                Err(match &self.process {
                    Some(process) => process.never_reached(self.target, waiting),
                    None => nothing_came(self.target, waiting),
                })
            }
        };
        self.wire.shutdown();
        drop(self.process);
        joined
    }
}

/// What happens on a carried connection.
enum Event {
    ServerAnswered,
    ClientEnded,
    RouteClosed,
}

/// Copies the client's bytes to the route until the client's input ends.
/// `false` where the route refused them first.
fn send(mut input: impl Read, mut wire: Wire) -> bool {
    let mut chunk = vec![0_u8; CHUNK_BYTES];
    loop {
        let read = match input.read(&mut chunk) {
            Ok(0) | Err(_) => return true,
            Ok(read) => read,
        };
        if wire.write_all(&chunk[..read]).is_err() {
            return false;
        }
    }
}

/// Copies the route's bytes to the client until either side ends, and tells
/// of the first ones.
fn receive(mut wire: Wire, mut output: impl Write, tell: &mpsc::Sender<Event>) -> Event {
    let mut chunk = vec![0_u8; CHUNK_BYTES];
    let mut answered = false;
    loop {
        let read = match wire.read(&mut chunk) {
            Ok(0) | Err(_) => return Event::RouteClosed,
            Ok(read) => read,
        };
        if !answered {
            answered = true;
            let _ = tell.send(Event::ServerAnswered);
        }
        if output
            .write_all(&chunk[..read])
            .and_then(|()| output.flush())
            .is_err()
        {
            return Event::ClientEnded;
        }
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> Result<(), SshTransportError> {
    thread::Builder::new()
        .name(name.to_string())
        .spawn(work)
        .map(drop)
        .map_err(SshTransportError::runtime)
}

/// `host, port N`, and the proxy it is reached through.
fn target(endpoint: &SshEndpoint, route: Option<&ProxyRoute>) -> String {
    let place = format!("{}, port {}", endpoint.host, endpoint.port);
    match route {
        Some(route) => format!("{place} through {route}"),
        None => place,
    }
}

/// A TCP connection to `endpoint`, trying each of its addresses within what
/// is left of `limit`.
fn dial(
    endpoint: &SshEndpoint,
    limit: Duration,
    target: &str,
) -> Result<TcpStream, SshTransportError> {
    let failed = |detail: String| SshTransportError::Connect {
        target: target.to_string(),
        detail,
    };
    let deadline = Instant::now() + limit;
    let addresses = (endpoint.host.as_str(), endpoint.port)
        .to_socket_addrs()
        .map_err(|error| failed(error.to_string()))?;
    let mut last = None;
    for address in addresses {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(&address, left) {
            Ok(stream) => {
                // An SSH session sends small packets that must not wait.
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(error) => last = Some(error),
        }
    }
    Err(failed(last.map_or_else(
        || "no address answered in time".to_string(),
        |error| error.to_string(),
    )))
}

/// The route's end of the connection.
enum Wire {
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl Wire {
    fn try_clone(&self) -> io::Result<Self> {
        Ok(match self {
            Self::Unix(stream) => Self::Unix(stream.try_clone()?),
            Self::Tcp(stream) => Self::Tcp(stream.try_clone()?),
        })
    }

    /// Wakes both copies, wherever they wait on the wire.
    fn shutdown(&self) {
        let _ = match self {
            Self::Unix(stream) => stream.shutdown(Shutdown::Both),
            Self::Tcp(stream) => stream.shutdown(Shutdown::Both),
        };
    }
}

impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Unix(stream) => stream.read(buffer),
            Self::Tcp(stream) => stream.read(buffer),
        }
    }
}

impl Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Unix(stream) => stream.write(bytes),
            Self::Tcp(stream) => stream.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Unix(stream) => stream.flush(),
            Self::Tcp(stream) => stream.flush(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const LIMIT: Duration = Duration::from_secs(5);

    fn endpoint(port: u16) -> SshEndpoint {
        SshEndpoint {
            host: "127.0.0.1".into(),
            port,
        }
    }

    /// A joint to a TCP server that runs `serve` on its one connection.
    fn joint_to(serve: impl FnOnce(TcpStream) + Send + 'static) -> Joint {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || serve(listener.accept().unwrap().0));
        Destination::direct(endpoint(port), "dev")
            .join(Duration::from_secs(5))
            .unwrap()
    }

    #[test]
    fn carries_both_ways_until_the_client_closes() {
        let joint = joint_to(|mut server| {
            let mut asked = [0_u8; 5];
            server.read_exact(&mut asked).unwrap();
            assert_eq!(&asked, b"hello");
            server.write_all(b"world").unwrap();
            // Holds the connection open: only the client ends it.
            let _ = server.read(&mut [0_u8; 1]);
        });
        let (client, input) = UnixStream::pair().unwrap();
        let (output, mut answers) = UnixStream::pair().unwrap();
        let carried = thread::spawn(move || joint.carry(input, output, LIMIT));
        (&client).write_all(b"hello").unwrap();
        let mut answer = [0_u8; 5];
        answers.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, b"world");
        drop(client);
        assert_eq!(carried.join().unwrap().unwrap(), Joined::ByClient);
    }

    #[test]
    fn a_route_closed_after_an_answer_ends_by_the_server() {
        let joint = joint_to(|mut server| server.write_all(b"SSH-2.0-lab\r\n").unwrap());
        let (_client, input) = UnixStream::pair().unwrap();
        let (output, _answers) = UnixStream::pair().unwrap();
        assert_eq!(joint.carry(input, output, LIMIT).unwrap(), Joined::ByServer);
    }

    #[test]
    fn a_route_closed_before_any_answer_never_reached_the_server() {
        let joint = joint_to(drop);
        let (_client, input) = UnixStream::pair().unwrap();
        let (output, _answers) = UnixStream::pair().unwrap();
        let error = joint.carry(input, output, LIMIT).unwrap_err();
        assert_eq!(error.code(), "hmux_ssh_unreachable");
        assert!(error.to_string().contains("127.0.0.1, port"), "{error}");
    }

    #[test]
    fn a_server_that_says_nothing_in_time_is_not_waited_for() {
        let joint = joint_to(|mut server| {
            // Held open, and silent, until the route leaves.
            let _ = server.read(&mut [0_u8; 1]);
        });
        let (_client, input) = UnixStream::pair().unwrap();
        let (output, _answers) = UnixStream::pair().unwrap();
        let error = joint
            .carry(input, output, Duration::from_millis(100))
            .unwrap_err();
        assert_eq!(error.code(), "hmux_ssh_unreachable");
        assert!(
            error.to_string().contains("did not answer in time"),
            "{error}"
        );
    }

    /// Once it has answered, nothing bounds the connection.
    #[test]
    fn a_server_that_answered_is_carried_past_the_limit() {
        let limit = Duration::from_millis(100);
        let joint = joint_to(move |mut server| {
            server.write_all(b"SSH").unwrap();
            thread::sleep(limit * 3);
            server.write_all(b"-2.0").unwrap();
        });
        let (_client, input) = UnixStream::pair().unwrap();
        let (output, mut answers) = UnixStream::pair().unwrap();
        assert_eq!(joint.carry(input, output, limit).unwrap(), Joined::ByServer);
        let mut answer = String::new();
        answers.read_to_string(&mut answer).unwrap();
        assert_eq!(answer, "SSH-2.0");
    }

    #[test]
    fn an_address_nothing_answers_at_is_refused_before_carrying() {
        // The local end of a connection kept until the test ends: no other
        // socket can listen there, and every connection to it is refused. A
        // port that is only bound does not do: macOS ignores a connection to
        // it, and this test then passed only by its time limit (#2862). It is
        // bound before it connects: Linux may give a port that `connect`
        // picked to another connection as well, and the dial could then reach
        // itself.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let kept = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .unwrap()
            .block_on(async {
                let socket = tokio::net::TcpSocket::new_v4()?;
                socket.bind("127.0.0.1:0".parse().unwrap())?;
                socket.connect(address).await?.into_std()
            })
            .unwrap();
        let port = kept.local_addr().unwrap().port();
        let Err(error) = Destination::direct(endpoint(port), "dev").join(Duration::from_secs(5))
        else {
            panic!("a closed port was joined");
        };
        assert_eq!(error.code(), "hmux_ssh_unreachable");
    }

    #[test]
    fn names_the_proxy_a_route_goes_through() {
        let route = ProxyRoute::Jump(vec!["bastion".into(), "inner".into()]);
        assert_eq!(
            target(&endpoint(2222), Some(&route)),
            "127.0.0.1, port 2222 through ProxyJump bastion,inner"
        );
        assert_eq!(target(&endpoint(22), None), "127.0.0.1, port 22");
    }

    /// Whether every process of `group` is gone by `deadline`.
    fn group_gone_by(group: i32, deadline: Instant) -> bool {
        loop {
            // SAFETY: signal 0 only asks whether the group has a process.
            if unsafe { libc::kill(-group, 0) } != 0 {
                return io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_proxy_and_what_it_started_end_with_its_client() {
        // `sleep` stands for a hop the proxy starts in its group.
        let proxy = super::super::proxy::started("sleep 30 & exec cat");
        let group = proxy.process().process_group().unwrap();
        let (socket, process) = proxy.into_parts();
        let joint = Joint::new(Wire::Unix(socket), Some(process), "lab".into());
        let (client, input) = UnixStream::pair().unwrap();
        let (output, _answers) = UnixStream::pair().unwrap();
        let carried = thread::spawn(move || joint.carry(input, output, LIMIT));
        assert!(!group_gone_by(
            group,
            Instant::now() + Duration::from_millis(200)
        ));
        drop(client);
        assert_eq!(carried.join().unwrap().unwrap(), Joined::ByClient);
        assert!(group_gone_by(
            group,
            Instant::now() + Duration::from_secs(5)
        ));
    }

    #[test]
    fn a_stopper_ends_the_connection_as_its_client_would() {
        let proxy = super::super::proxy::started("sleep 30 & exec cat");
        let group = proxy.process().process_group().unwrap();
        let (socket, process) = proxy.into_parts();
        let joint = Joint::new(Wire::Unix(socket), Some(process), "lab".into());
        let stopper = joint.stopper().unwrap();
        // The client never closes its side.
        let (_client, input) = UnixStream::pair().unwrap();
        let (output, _answers) = UnixStream::pair().unwrap();
        let carried = thread::spawn(move || joint.carry(input, output, LIMIT));
        stopper.stop();
        assert_eq!(carried.join().unwrap().unwrap(), Joined::ByClient);
        assert!(group_gone_by(
            group,
            Instant::now() + Duration::from_secs(5)
        ));
    }
}
