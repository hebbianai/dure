//! A forward from this computer to a TCP port on a Host.
//!
//! Loopback listeners here, on 127.0.0.1 and ::1 with one port number, so a
//! browser's `localhost` reaches the forward whichever address it tries
//! first. Each connection they accept becomes a `direct-tcpip` channel on
//! the Host's shared SSH connection (`dialer.rs`), the one its terminals use:
//! a forward takes no login of its own and follows the Host's route and
//! pinned keys. The listeners stay for as long as the forward does, and the
//! SSH connection is dialled for the connections that arrive, so the next one
//! after a Host went away and came back reaches it again.
//!
//! Nothing listens beyond loopback, and the Host's SSH server is the one that
//! connects there: a forward reaches what the SSH user could reach on the
//! Host, nothing more.

use crate::dialer::{OpenDeadline, OpenFailure, splice_over_shared_connection};
use crate::error::{ForwardRefusal, SshTransportError};
use crate::halt::Halt;
use crate::session::{AuthenticatedSession, SshExecConfig};
use std::collections::BTreeSet;
use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// How long a loopback port gets to show that something here already
/// answers on it. A refusal on loopback is immediate.
const PROBE_TIMEOUT: Duration = Duration::from_millis(200);
/// Ports the system hands out to try after the preferred one, each of which
/// may already be taken on the other loopback address.
const EPHEMERAL_ATTEMPTS: usize = 8;
/// A listener that failed to accept (out of descriptors, most likely) tries
/// again after this rather than spin.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// Where the Host's SSH server connects a forwarded connection: an address on
/// the Host, or a name it resolves.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForwardTarget {
    pub host: String,
    pub port: u16,
}

impl fmt::Display for ForwardTarget {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(formatter, "[{}]:{}", self.host, self.port)
        } else {
            write!(formatter, "{}:{}", self.host, self.port)
        }
    }
}

/// Why the last connection through a forward did not reach the Host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForwardFailure {
    /// A stable code ([`SshTransportError::code`] for transport failures).
    pub code: String,
    pub message: String,
}

impl From<SshTransportError> for ForwardFailure {
    fn from(error: SshTransportError) -> Self {
        Self {
            code: error.code().to_string(),
            message: error.to_string(),
        }
    }
}

/// Builds the SSH configuration for each dial, so a forward holds the
/// Host's description rather than a credential.
pub type ForwardDial = Arc<dyn Fn() -> Result<SshExecConfig, ForwardFailure> + Send + Sync>;

/// A running forward. Dropping it closes its listeners and ends every
/// connection it carries.
pub struct LocalForward {
    /// Released after the listeners close, when the fields drop.
    port: HeldPort,
    last_failure: Arc<Mutex<Option<ForwardFailure>>>,
    stop: Arc<Halt>,
    thread: Option<JoinHandle<()>>,
}

impl LocalForward {
    /// Listens on this computer's loopback at `preferred_port` when nothing
    /// here uses that number on 127.0.0.1 or ::1, otherwise at a free port,
    /// and forwards each connection to `to` through the Host `dial`
    /// describes.
    pub fn open(dial: ForwardDial, to: ForwardTarget, preferred_port: u16) -> io::Result<Self> {
        let (port, listeners) = choose_port(preferred_port, bind_loopback)?;
        let last_failure = Arc::new(Mutex::new(None));
        let stop = Arc::new(Halt::default());
        let thread = {
            let last_failure = Arc::clone(&last_failure);
            let stop = Arc::clone(&stop);
            thread::Builder::new()
                .name("hmux-ssh-forward".to_string())
                .spawn(move || serve(listeners, dial, to, last_failure, stop))?
        };
        Ok(Self {
            port,
            last_failure,
            stop,
            thread: Some(thread),
        })
    }

    #[must_use]
    pub fn local_port(&self) -> u16 {
        self.port.0
    }

    /// Why the most recent connection did not reach the Host; cleared by
    /// the next one that does.
    #[must_use]
    pub fn last_failure(&self) -> Option<ForwardFailure> {
        self.last_failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Drop for LocalForward {
    fn drop(&mut self) {
        self.stop.halt();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The listeners' thread: accepts until stopped and dials for each
/// connection on the blocking pool, where waiting for a handshake holds no
/// other connection.
fn serve(
    listeners: Vec<TcpListener>,
    dial: ForwardDial,
    to: ForwardTarget,
    last_failure: Arc<Mutex<Option<ForwardFailure>>>,
    stop: Arc<Halt>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            record(&last_failure, Err(SshTransportError::runtime(error).into()));
            return;
        }
    };
    runtime.block_on(async {
        let (arrived, mut arrivals) = tokio::sync::mpsc::unbounded_channel();
        for listener in listeners {
            match tokio::net::TcpListener::from_std(listener) {
                Ok(listener) => {
                    tokio::spawn(accept_each(listener, arrived.clone()));
                }
                Err(error) => {
                    record(&last_failure, Err(SshTransportError::runtime(error).into()));
                }
            }
        }
        drop(arrived);
        loop {
            tokio::select! {
                () = stop.halted() => break,
                arrival = arrivals.recv() => {
                    let Some(stream) = arrival else { break };
                    let dial = Arc::clone(&dial);
                    let to = to.clone();
                    let last_failure = Arc::clone(&last_failure);
                    let stop = Arc::clone(&stop);
                    tokio::task::spawn_blocking(move || {
                        if stop.is_halted() {
                            return;
                        }
                        let reached = dial().and_then(|config| {
                            splice_over_shared_connection(&config, &to, &stream, &stop)
                                .map_err(ForwardFailure::from)
                        });
                        record(&last_failure, reached);
                        // On success the connection's thread holds its own
                        // handle on the socket; this one closes only ours.
                    });
                }
            }
        }
    });
    // A dial still waiting for its handshake finishes on its own; the
    // listeners close now.
    runtime.shutdown_background();
}

async fn accept_each(
    listener: tokio::net::TcpListener,
    arrived: tokio::sync::mpsc::UnboundedSender<TcpStream>,
) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                let Ok(stream) = stream.into_std() else {
                    continue;
                };
                if arrived.send(stream).is_err() {
                    return;
                }
            }
            Err(_) => tokio::time::sleep(ACCEPT_BACKOFF).await,
        }
    }
}

fn record(last_failure: &Mutex<Option<ForwardFailure>>, reached: Result<(), ForwardFailure>) {
    *last_failure
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = reached.err();
}

/// `preferred` when `bind` takes it, otherwise the first port the system
/// hands out that `bind` takes. `bind(0)` asks the system for one.
fn choose_port<T>(
    preferred: u16,
    mut bind: impl FnMut(u16) -> io::Result<Option<T>>,
) -> io::Result<T> {
    if preferred != 0 {
        if let Some(bound) = bind(preferred)? {
            return Ok(bound);
        }
    }
    for _ in 0..EPHEMERAL_ATTEMPTS {
        if let Some(bound) = bind(0)? {
            return Ok(bound);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AddrInUse,
        "no port is free on both 127.0.0.1 and ::1",
    ))
}

/// Listeners on 127.0.0.1 and, where this computer has it, ::1, both at
/// `port` (one the system picks for 0). `None` when something here already
/// has that number on either address, so `localhost` would not mean the
/// forward.
///
/// Asking whether something answers comes first, because binding alone does
/// not tell: where the socket option the standard library sets lets a
/// loopback listener in beside another program's listener on every address
/// (macOS does), the bind succeeds and would take the port from it.
///
/// A port another forward of this process holds is taken without asking: the
/// question would be a connection through that forward to its Host.
fn bind_loopback(port: u16) -> io::Result<Option<(HeldPort, Vec<TcpListener>)>> {
    let preferred = match port {
        0 => None,
        port => match HeldPort::claim(port) {
            Some(held) if !answers(IpAddr::V4(Ipv4Addr::LOCALHOST), port) => Some(held),
            _ => return Ok(None),
        },
    };
    let v4 = match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
        Ok(listener) => listener,
        Err(error) if taken(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    let Some(held) = preferred.or_else(|| {
        v4.local_addr()
            .ok()
            .and_then(|bound| HeldPort::claim(bound.port()))
    }) else {
        return Ok(None);
    };
    let port = held.0;
    if answers(IpAddr::V6(Ipv6Addr::LOCALHOST), port) {
        return Ok(None);
    }
    let mut listeners = vec![v4];
    match TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
        Ok(v6) => listeners.push(v6),
        Err(error) if taken(&error) => return Ok(None),
        // This computer has no IPv6 loopback; 127.0.0.1 alone is localhost.
        Err(_) => {}
    }
    for listener in &listeners {
        listener.set_nonblocking(true)?;
    }
    Ok(Some((held, listeners)))
}

/// A loopback port one of this process's forwards holds, from choosing it
/// until its listeners have closed.
struct HeldPort(u16);

/// Every port a [`HeldPort`] names.
static HELD_PORTS: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());

impl HeldPort {
    /// `None` when another forward holds `port` already.
    fn claim(port: u16) -> Option<Self> {
        let claimed = HELD_PORTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(port);
        // Made only once the lock is released: a refused claim must not drop
        // a `HeldPort`, whose drop would release the other forward's port.
        claimed.then(|| Self(port))
    }
}

impl Drop for HeldPort {
    fn drop(&mut self) {
        HELD_PORTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.0);
    }
}

fn answers(address: IpAddr, port: u16) -> bool {
    TcpStream::connect_timeout(&SocketAddr::new(address, port), PROBE_TIMEOUT).is_ok()
}

/// Ports below 1024 are refused to a normal user on some systems: taken, as
/// far as choosing one goes.
fn taken(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
    )
}

/// A connection accepted here, for the connection's thread to splice.
pub(crate) struct ForwardRequest {
    pub(crate) to: ForwardTarget,
    pub(crate) stream: TcpStream,
    /// The forward's own stop: halted when it closes.
    pub(crate) stop: Arc<Halt>,
    pub(crate) report: SyncSender<Result<(), OpenFailure>>,
}

/// Whether the SSH connection a splice ran on is still usable.
pub(crate) enum Spliced {
    ConnectionUp,
    ConnectionGone,
}

/// Opens the `direct-tcpip` channel, reports whether the Host accepted it,
/// then copies both ways until either side closes or the forward or the
/// connection (`connection`) halts. Runs on the connection's thread.
pub(crate) async fn splice(
    session: &AuthenticatedSession,
    request: ForwardRequest,
    deadline: OpenDeadline,
    connection: &Halt,
) -> Spliced {
    let ForwardRequest {
        to,
        stream,
        stop,
        report,
    } = request;
    let refuse = |error: SshTransportError| {
        let _ = report.send(Err(OpenFailure::Refused(error)));
        Spliced::ConnectionUp
    };
    let originator = stream
        .peer_addr()
        .unwrap_or_else(|_| SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0));
    let open = session.channel_open_direct_tcpip(
        to.host.clone(),
        u32::from(to.port),
        originator.ip().to_string(),
        u32::from(originator.port()),
    );
    let opened = tokio::select! {
        () = stop.halted() => {
            return refuse(SshTransportError::runtime(io::Error::other(
                "the forward was closed",
            )));
        }
        () = connection.halted() => {
            let _ = report.send(Err(OpenFailure::connection_gone(
                "the shared SSH connection closed while the forward opened",
            )));
            return Spliced::ConnectionGone;
        }
        opened = tokio::time::timeout_at(deadline.at.into(), open) => opened,
    };
    let channel = match opened {
        Ok(Ok(channel)) => channel,
        Ok(Err(russh::Error::ChannelOpenFailure(reason))) => {
            return refuse(SshTransportError::ForwardRefused {
                to: to.to_string(),
                refusal: refusal_of(reason),
            });
        }
        Ok(Err(error)) if !session.is_closed() => {
            return refuse(SshTransportError::ForwardRefused {
                to: to.to_string(),
                refusal: ForwardRefusal::Other(error.to_string()),
            });
        }
        Ok(Err(error)) => {
            let _ = report.send(Err(OpenFailure::connection_gone(&format!(
                "the shared SSH connection closed: {error}"
            ))));
            return Spliced::ConnectionGone;
        }
        Err(_) => return refuse(deadline.expired("opening the SSH forward channel")),
    };
    let local = stream
        .set_nonblocking(true)
        .and_then(|()| tokio::net::TcpStream::from_std(stream));
    let mut local = match local {
        Ok(local) => local,
        Err(error) => {
            let _ = channel.close().await;
            return refuse(SshTransportError::runtime(error));
        }
    };
    if report.send(Ok(())).is_err() {
        // The dial gave up waiting and counted this connection as failed.
        let _ = channel.close().await;
        return Spliced::ConnectionUp;
    }
    let mut remote = channel.into_stream();
    tokio::select! {
        () = stop.halted() => {}
        () = connection.halted() => {}
        _ = tokio::io::copy_bidirectional(&mut local, &mut remote) => {}
    }
    Spliced::ConnectionUp
}

fn refusal_of(reason: russh::ChannelOpenFailure) -> ForwardRefusal {
    match reason {
        russh::ChannelOpenFailure::AdministrativelyProhibited => ForwardRefusal::Prohibited,
        russh::ChannelOpenFailure::ConnectFailed => ForwardRefusal::Unanswered,
        russh::ChannelOpenFailure::UnknownChannelType => {
            ForwardRefusal::Other("the server does not know direct-tcpip channels".to_string())
        }
        russh::ChannelOpenFailure::ResourceShortage => {
            ForwardRefusal::Other("the server is out of resources".to_string())
        }
        russh::ChannelOpenFailure::Other { reason, .. } => ForwardRefusal::Other(reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_preferred_port_is_kept_when_free_and_replaced_when_taken() {
        let mut asked = Vec::new();
        let chosen = choose_port(3000, |port| {
            asked.push(port);
            Ok(Some(port))
        })
        .unwrap();
        assert_eq!((chosen, asked), (3000, vec![3000]));

        let mut asked = Vec::new();
        let chosen = choose_port(3000, |port| {
            asked.push(port);
            Ok((port == 0).then_some(54_321))
        })
        .unwrap();
        assert_eq!((chosen, asked), (54_321, vec![3000, 0]));
    }

    #[test]
    fn a_system_port_taken_on_the_other_loopback_is_asked_for_again_then_given_up() {
        let mut attempts = 0;
        let chosen = choose_port(0, |_| {
            attempts += 1;
            Ok((attempts == 3).then_some(attempts))
        })
        .unwrap();
        assert_eq!(chosen, 3);

        let mut attempts = 0;
        let error = choose_port::<u16>(8080, |_| {
            attempts += 1;
            Ok(None)
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AddrInUse);
        assert_eq!(attempts, 1 + EPHEMERAL_ATTEMPTS);
    }

    #[test]
    fn a_bind_error_other_than_taken_is_the_answer() {
        let error = choose_port::<u16>(8080, |_| {
            Err(io::Error::new(io::ErrorKind::Unsupported, "no sockets"))
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }

    /// Real sockets: a port something here listens on is not taken from it,
    /// and a free one is kept.
    #[test]
    fn a_port_in_use_on_loopback_is_left_to_its_owner() {
        let other_program = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let in_use = other_program.local_addr().unwrap().port();
        let (held, listeners) = choose_port(in_use, bind_loopback).unwrap();
        let port = held.0;
        assert_ne!(port, in_use);
        assert!(
            listeners
                .iter()
                .all(|listener| listener.local_addr().unwrap().port() == port)
        );
        assert!(
            listeners
                .iter()
                .all(|listener| listener.local_addr().unwrap().ip().is_loopback())
        );
        drop((held, listeners));

        let free = {
            let probe = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            probe.local_addr().unwrap().port()
        };
        let (held, _listeners) = choose_port(free, bind_loopback).unwrap();
        assert_eq!(held.0, free);
    }

    /// A port another forward here holds is never asked whether it answers:
    /// the question would reach that forward's Host.
    #[test]
    fn a_port_another_forward_holds_is_taken_without_a_connection() {
        let (held, listeners) = choose_port(0, bind_loopback).unwrap();
        let forwarded = held.0;
        let (other, _other_listeners) = choose_port(forwarded, bind_loopback).unwrap();
        assert_ne!(other.0, forwarded);
        for listener in &listeners {
            let stray = listener.accept();
            assert!(
                matches!(&stray, Err(error) if error.kind() == io::ErrorKind::WouldBlock),
                "the held port was asked: {stray:?}"
            );
        }
        drop((held, listeners));
        assert!(HeldPort::claim(forwarded).is_some(), "closing releases it");
    }

    #[test]
    fn a_target_on_ipv6_is_written_with_brackets() {
        let target = |host: &str| ForwardTarget {
            host: host.to_string(),
            port: 8000,
        };
        assert_eq!(target("::1").to_string(), "[::1]:8000");
        assert_eq!(target("127.0.0.1").to_string(), "127.0.0.1:8000");
        assert_eq!(target("localhost").to_string(), "localhost:8000");
    }
}
