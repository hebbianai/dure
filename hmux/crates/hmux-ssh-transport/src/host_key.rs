//! Bounded SSH host-key observation without authentication or an exec channel.

use crate::error::SshTransportError;
use crate::route::{Destination, HostKey, ProxyStream};
use crate::session::{
    KEEPALIVE_INTERVAL, SshEndpoint, client_config, connect_over, host_key_algorithms,
};
use russh::keys::{HashAlg, PublicKey, PublicKeyOrCertificate};
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tokio::net::{TcpStream, lookup_host};
use tokio::time::timeout;

/// How long an address that does not answer is dialled.
const DIAL_LIMIT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservedHostKey {
    algorithm: String,
    fingerprint_sha256: [u8; 32],
}

impl ObservedHostKey {
    #[must_use]
    pub fn algorithm(&self) -> &str {
        &self.algorithm
    }

    #[must_use]
    pub fn fingerprint_sha256(&self) -> [u8; 32] {
        self.fingerprint_sha256
    }

    #[must_use]
    pub fn fingerprint(&self) -> String {
        russh::keys::ssh_key::Fingerprint::Sha256(self.fingerprint_sha256).to_string()
    }
}

/// Whether a TCP connection to a server stood while its key was read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServerConnection {
    /// None did: the dial was refused, ran out of time, or had no route or no
    /// address, be it the server's own or that of a jump host on the way.
    NeverStood,
    /// One did, whatever came of it, or nothing proves that none did.
    MayHaveStood,
}

impl ServerConnection {
    pub(crate) fn unless(never_stood: bool) -> Self {
        match never_stood {
            true => Self::NeverStood,
            false => Self::MayHaveStood,
        }
    }
}

/// Why a server's key was not read.
#[derive(Clone, Debug)]
pub struct UnreadHostKey {
    pub error: SshTransportError,
    pub connection: ServerConnection,
}

impl From<SshTransportError> for UnreadHostKey {
    fn from(error: SshTransportError) -> Self {
        let connection = ServerConnection::MayHaveStood;
        Self { error, connection }
    }
}

struct Observer {
    observed: Arc<Mutex<Option<PublicKey>>>,
}

impl russh::client::Handler for Observer {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // The client never advertises host-certificate algorithms (russh's
        // default), so a conforming server offers a plain key.
        let PublicKeyOrCertificate::PublicKey {
            key: server_public_key,
            ..
        } = server_key
        else {
            return Ok(false);
        };
        *self.observed.lock().expect("observed host-key lock") = Some(server_public_key.clone());
        // The server has proven the key. Observation grants no trust: returning
        // false ends the handshake before authentication, channel creation, or
        // command execution.
        Ok(false)
    }
}

/// Observes the key sshd actually offers at one endpoint.
///
/// This is intentionally separate from [`crate::HostKeyPolicy`]: observation
/// creates no accept-any policy and cannot be reused to authenticate a session.
pub fn observe_server_host_key(
    endpoint: SshEndpoint,
    timeout: Duration,
) -> Result<ObservedHostKey, SshTransportError> {
    let key = observe_blocking(endpoint, None, &host_key_algorithms(&[]), timeout)
        .map_err(|unread| unread.error)?;
    let fingerprint_sha256 = key
        .fingerprint(HashAlg::Sha256)
        .sha256()
        .expect("a SHA-256 fingerprint contains a SHA-256 digest");
    Ok(ObservedHostKey {
        algorithm: key.algorithm().as_str().to_string(),
        fingerprint_sha256,
    })
}

/// The key the server at `destination` shows when it is asked for host keys
/// proven with `algorithms`, in their order. Nothing signs in to it; a route
/// signs in to its jump hosts, as for every connection.
pub fn read_server_host_key(
    destination: &mut Destination,
    algorithms: &[&str],
    timeout: Duration,
) -> Result<HostKey, UnreadHostKey> {
    let proxy = destination.open()?;
    let endpoint = destination.endpoint.clone();
    let key = observe_blocking(endpoint, proxy, algorithms, timeout)?;
    let key = key.to_bytes().ok().and_then(|key| HostKey::from_wire(&key));
    Ok(key.ok_or_else(|| SshTransportError::Connect {
        target: target_of(&destination.endpoint),
        detail: "the server's host key could not be read".to_string(),
    })?)
}

fn target_of(endpoint: &SshEndpoint) -> String {
    format!("{}:{}", endpoint.host, endpoint.port)
}

fn observe_blocking(
    endpoint: SshEndpoint,
    proxy: Option<ProxyStream>,
    algorithms: &[&str],
    timeout: Duration,
) -> Result<PublicKey, UnreadHostKey> {
    let client = client_config(algorithms, KEEPALIVE_INTERVAL);
    thread::Builder::new()
        .name("hmux-ssh-host-key-observer".to_string())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(SshTransportError::runtime)?;
            // A route's proxy may have connected; without one only a dial says so.
            let stood = AtomicBool::new(proxy.is_some());
            let observing = async {
                let deadline = Instant::now() + timeout;
                let observed = observe(&endpoint, proxy, client, deadline, &stood);
                tokio::time::timeout(timeout, observed).await
            };
            let observed = runtime.block_on(observing);
            // A hostname lookup may occupy Tokio's blocking pool after its
            // future is cancelled. It must not turn this bounded probe into an
            // unbounded runtime drop on the caller's worker thread.
            runtime.shutdown_timeout(Duration::ZERO);
            let late = SshTransportError::Timeout {
                phase: "SSH host-key observation",
                after: timeout,
            };
            // Time that ran out before any connection stood, in a hostname
            // lookup or a dial, did not reach the server either.
            let connection = ServerConnection::unless(!stood.load(Ordering::Relaxed));
            observed.unwrap_or(Err(UnreadHostKey {
                error: late,
                connection,
            }))
        })
        .map_err(SshTransportError::runtime)?
        .join()
        .map_err(|_| {
            SshTransportError::runtime(io::Error::other("SSH host-key observer panicked"))
        })?
}

/// A TCP connection to `endpoint`, at the first of its addresses that takes one.
async fn dial(
    endpoint: &SshEndpoint,
    stood: &AtomicBool,
) -> Result<TcpStream, (io::Error, ServerConnection)> {
    let place = (endpoint.host.as_str(), endpoint.port);
    match lookup_host(place).await {
        Ok(addresses) => dial_each(&addresses.collect::<Vec<_>>(), stood).await,
        Err(error) => Err((error, ServerConnection::NeverStood)),
    }
}

/// Tries `addresses` in their order, each with its share of [`DIAL_LIMIT`]. A
/// failure is that of them all, and one that may have reached the server counts
/// whatever the others say. `stood` is set as soon as one may have, for a
/// caller whose own time runs out before this returns.
async fn dial_each(
    addresses: &[SocketAddr],
    stood: &AtomicBool,
) -> Result<TcpStream, (io::Error, ServerConnection)> {
    let share = DIAL_LIMIT.div_f64(addresses.len().clamp(1, 4) as f64);
    let mut failed = io::Error::new(io::ErrorKind::NotFound, "it has no address");
    let mut never_stood = true;
    for address in addresses {
        match timeout(share, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => {
                stood.store(true, Ordering::Relaxed);
                return Ok(stream);
            }
            Ok(Err(error)) => failed = error,
            Err(_) => failed = io::Error::new(io::ErrorKind::TimedOut, "it did not answer in time"),
        }
        if may_have_stood(&failed) {
            never_stood = false;
            stood.store(true, Ordering::Relaxed);
        }
    }
    Err((failed, ServerConnection::unless(never_stood)))
}

/// Whether a dial that failed with `error` may have reached its server: one
/// that takes a connection and resets it at once can fail the dial itself. One
/// that this computer forbade says nothing of the server.
fn may_have_stood(error: &io::Error) -> bool {
    use io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, PermissionDenied};
    matches!(
        error.kind(),
        ConnectionReset | ConnectionAborted | BrokenPipe | PermissionDenied
    )
}

async fn observe(
    endpoint: &SshEndpoint,
    proxy: Option<ProxyStream>,
    client: Arc<russh::client::Config>,
    deadline: Instant,
    stood: &AtomicBool,
) -> Result<PublicKey, UnreadHostKey> {
    let observed = Arc::new(Mutex::new(None));
    let observer = Observer {
        observed: Arc::clone(&observed),
    };
    let target = target_of(endpoint);
    let process = proxy.as_ref().map(ProxyStream::process);
    let result = match (proxy, &process) {
        (Some(proxy), Some(process)) => {
            match connect_over(proxy, client, observer, deadline).await {
                Some(connected) => connected,
                None => {
                    let connection = process.connection(true);
                    let error = process.never_reached(target, true);
                    return Err(UnreadHostKey { error, connection });
                }
            }
        }
        _ => match dial(endpoint, stood).await {
            Ok(stream) => russh::client::connect_stream(client, stream, observer).await,
            Err((error, connection)) => {
                let detail = error.to_string();
                let error = SshTransportError::Connect { target, detail };
                return Err(UnreadHostKey { error, connection });
            }
        },
    };
    if let Some(host_key) = observed.lock().expect("observed host-key lock").take() {
        return Ok(host_key);
    }
    let error = match result {
        Err(error) => SshTransportError::not_connected(target, &error, |error| {
            process
                .as_ref()
                .map_or_else(|| error.to_string(), |process| process.explain(error))
        }),
        Ok(_) => SshTransportError::Connect {
            target,
            detail: "the SSH handshake offered no host key".to_string(),
        },
    };
    // Asked once the words of a route that ended are there.
    let connection = process.map_or(ServerConnection::MayHaveStood, |process| {
        process.connection(false)
    });
    Err(UnreadHostKey { error, connection })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn every_address_of_a_server_is_dialled() {
        let local = "127.0.0.1:0";
        let server = std::net::TcpListener::bind(local).unwrap();
        let open = server.local_addr().unwrap();
        let closed = std::net::TcpListener::bind(local)
            .unwrap()
            .local_addr()
            .unwrap();

        let stood = AtomicBool::new(false);
        let stream = dial_each(&[closed, open], &stood).await.unwrap();
        assert_eq!(stream.peer_addr().unwrap(), open);
        assert!(stood.load(Ordering::Relaxed));
        for addresses in [&[closed, closed][..], &[]] {
            let stood = AtomicBool::new(false);
            let (_, connection) = dial_each(addresses, &stood).await.unwrap_err();
            assert_eq!(connection, ServerConnection::NeverStood, "{addresses:?}");
            assert!(!stood.load(Ordering::Relaxed), "{addresses:?}");
        }
    }

    /// Time that runs out while the name is still being looked up, or while a
    /// dial still waits, ends before any connection stood: the server was not
    /// reached. A name nothing answers for at once (`.invalid` never resolves)
    /// keeps the lookup going when no time is given.
    #[test]
    fn time_that_ran_out_before_a_connection_did_not_reach_the_server() {
        let endpoint = SshEndpoint {
            host: "no-such-host.invalid".to_string(),
            port: 22,
        };
        let algorithms = host_key_algorithms(&[]);
        let unread = observe_blocking(endpoint, None, &algorithms, Duration::ZERO).unwrap_err();
        assert_eq!(
            unread.connection,
            ServerConnection::NeverStood,
            "{}",
            unread.error
        );
    }

    /// A server that takes a connection and resets it at once can fail the dial.
    #[test]
    fn a_dial_fails_without_a_connection_unless_the_failure_says_otherwise() {
        use io::ErrorKind as Kind;
        for kind in [
            Kind::ConnectionRefused,
            Kind::TimedOut,
            Kind::HostUnreachable,
            Kind::NetworkUnreachable,
            Kind::NotFound,
        ] {
            assert!(!may_have_stood(&kind.into()), "{kind:?}");
        }
        for kind in [
            Kind::ConnectionReset,
            Kind::ConnectionAborted,
            Kind::BrokenPipe,
            Kind::PermissionDenied,
        ] {
            assert!(may_have_stood(&kind.into()), "{kind:?}");
        }
    }
}
