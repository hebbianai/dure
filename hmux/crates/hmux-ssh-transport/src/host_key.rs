//! Bounded SSH host-key observation without authentication or an exec channel.

use crate::error::SshTransportError;
use crate::route::{Destination, HostKey, ProxyStream};
use crate::session::{
    KEEPALIVE_INTERVAL, SshEndpoint, client_config, connect_over, host_key_algorithms,
};
use russh::keys::{HashAlg, PublicKey, PublicKeyOrCertificate};
use std::io;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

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
    let key = observe_blocking(endpoint, None, &host_key_algorithms(&[]), timeout)?;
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
) -> Result<HostKey, SshTransportError> {
    let proxy = destination.open()?;
    let endpoint = destination.endpoint.clone();
    let key = observe_blocking(endpoint, proxy, algorithms, timeout)?;
    let key = key.to_bytes().ok().and_then(|key| HostKey::from_wire(&key));
    key.ok_or_else(|| SshTransportError::Connect {
        target: target_of(&destination.endpoint),
        detail: "the server's host key could not be read".to_string(),
    })
}

fn target_of(endpoint: &SshEndpoint) -> String {
    format!("{}:{}", endpoint.host, endpoint.port)
}

fn observe_blocking(
    endpoint: SshEndpoint,
    proxy: Option<ProxyStream>,
    algorithms: &[&str],
    timeout: Duration,
) -> Result<PublicKey, SshTransportError> {
    let client = client_config(algorithms, KEEPALIVE_INTERVAL);
    thread::Builder::new()
        .name("hmux-ssh-host-key-observer".to_string())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(SshTransportError::runtime)?;
            let observing = async {
                let observed = observe(&endpoint, proxy, client, Instant::now() + timeout);
                tokio::time::timeout(timeout, observed).await
            };
            let observed = runtime.block_on(observing);
            // A hostname lookup may occupy Tokio's blocking pool after its
            // future is cancelled. It must not turn this bounded probe into an
            // unbounded runtime drop on the caller's worker thread.
            runtime.shutdown_timeout(Duration::ZERO);
            observed.unwrap_or(Err(SshTransportError::Timeout {
                phase: "SSH host-key observation",
                after: timeout,
            }))
        })
        .map_err(SshTransportError::runtime)?
        .join()
        .map_err(|_| {
            SshTransportError::runtime(io::Error::other("SSH host-key observer panicked"))
        })?
}

async fn observe(
    endpoint: &SshEndpoint,
    proxy: Option<ProxyStream>,
    client: Arc<russh::client::Config>,
    deadline: Instant,
) -> Result<PublicKey, SshTransportError> {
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
                None => return Err(process.never_reached(target, true)),
            }
        }
        _ => {
            let dialled = tokio::net::TcpStream::connect((endpoint.host.as_str(), endpoint.port));
            match tokio::time::timeout(DIAL_LIMIT, dialled).await {
                Ok(Ok(stream)) => russh::client::connect_stream(client, stream, observer).await,
                Ok(Err(error)) => Err(russh::Error::IO(error)),
                Err(_) => {
                    return Err(SshTransportError::Timeout {
                        phase: "dialling the SSH server",
                        after: DIAL_LIMIT,
                    });
                }
            }
        }
    };
    if let Some(host_key) = observed.lock().expect("observed host-key lock").take() {
        return Ok(host_key);
    }
    Err(match (result, &process) {
        // Of a route that ended: which machine it did not get past.
        (Err(error), Some(process))
            if process.has_jump_hosts() && !matches!(error, russh::Error::NoCommonAlgo { .. }) =>
        {
            process.ended(target)
        }
        (Err(error), _) => SshTransportError::not_connected(target, &error, |error| {
            process
                .as_ref()
                .map_or_else(|| error.to_string(), |process| process.explain(error))
        }),
        (Ok(_), _) => SshTransportError::Connect {
            target,
            detail: "the SSH handshake offered no host key".to_string(),
        },
    })
}
