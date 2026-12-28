//! TLS end to end with the hub, trusting one certificate.

use crate::{HubClientError, TimedSocket};
use dure_hub_protocol::fingerprint;
use dure_hub_protocol::socket::end_connection;
use dure_hub_protocol::team::{HELLO_EXPORTER_LABEL, SessionValue};
use dure_hub_protocol::tls::{TlsInterrupt, TlsReader, TlsWriter};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, PeerIncompatible, SignatureScheme,
    StreamOwned,
};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

/// A TLS session with the pinned hub under a deadline: the one it was dialled
/// with until the hub acknowledges.
///
/// Only [`attach_tls`] makes one, once the hub's certificate was the pinned
/// one. So whoever takes this type, to send a credential on it, need not ask.
/// Nobody else can wrap a connection of their own, whose certificate may not
/// have been checked:
///
/// ```compile_fail,E0423
/// use dure_hub_client::{TimedSocket, TimedStream};
/// use rustls::{ClientConnection, StreamOwned};
///
/// fn unchecked(connection: ClientConnection, socket: TimedSocket) -> TimedStream {
///     TimedStream(StreamOwned::new(connection, socket))
/// }
/// ```
///
/// The same lines without this type compile, so it is the type that refuses:
///
/// ```
/// use dure_hub_client::TimedSocket;
/// use rustls::{ClientConnection, StreamOwned};
///
/// fn unchecked(
///     connection: ClientConnection,
///     socket: TimedSocket,
/// ) -> StreamOwned<ClientConnection, TimedSocket> {
///     StreamOwned::new(connection, socket)
/// }
/// ```
#[derive(Debug)]
pub struct TimedStream(StreamOwned<ClientConnection, TimedSocket>);

/// A TLS session with the pinned hub, past the deadline it was opened under.
///
/// Only [`opened`] makes one, from a [`TimedStream`]:
///
/// ```compile_fail,E0423
/// use dure_hub_client::HubStream;
/// use rustls::{ClientConnection, StreamOwned};
/// use std::net::TcpStream;
///
/// fn unchecked(connection: ClientConnection, socket: TcpStream) -> HubStream {
///     HubStream(StreamOwned::new(connection, socket))
/// }
/// ```
///
/// Here too only the type refuses:
///
/// ```
/// use dure_hub_client::HubStream;
/// use rustls::{ClientConnection, StreamOwned};
/// use std::net::TcpStream;
///
/// fn unchecked(
///     connection: ClientConnection,
///     socket: TcpStream,
/// ) -> (StreamOwned<ClientConnection, TcpStream>, Option<HubStream>) {
///     (StreamOwned::new(connection, socket), None)
/// }
/// ```
#[derive(Debug)]
pub struct HubStream(StreamOwned<ClientConnection, TcpStream>);

/// The session without the deadline it was opened under: from here each read
/// and write has the protocol's own wait.
///
/// [`crate::handshake`] ends with this. The phone, which greets in its own
/// words, calls it after [`attach_tls`].
#[must_use]
pub fn opened(stream: TimedStream) -> HubStream {
    let StreamOwned { conn, sock } = stream.0;
    HubStream(StreamOwned::new(conn, sock.opened()))
}

impl TimedStream {
    /// What comes next has `budget`, from now.
    pub(crate) fn allow(&mut self, budget: Duration) {
        self.0.sock.allow(budget);
    }

    /// The value a team credential is signed over. Both ends of this session
    /// derive it, and no other session has it.
    pub(crate) fn session_value(&self) -> Result<SessionValue, HubClientError> {
        self.0
            .conn
            .export_keying_material(SessionValue::default(), HELLO_EXPORTER_LABEL, None)
            .map_err(|error| HubClientError::Protocol(error.to_string()))
    }

    /// End the connection for every handle to it.
    pub(crate) fn close(&self) {
        self.0.sock.close();
    }

    pub(crate) fn closer(&self) -> io::Result<Closer> {
        self.0.sock.second_handle().map(Closer)
    }
}

impl HubStream {
    /// A handle that ends this connection from another thread.
    ///
    /// # Errors
    /// When the system gives no second handle to the socket.
    pub fn closer(&self) -> io::Result<Closer> {
        self.0.sock.try_clone().map(Closer)
    }

    /// The session as a reader and a writer that do not wait for each other,
    /// and what interrupts both ([`dure_hub_protocol::tls::split`]).
    ///
    /// # Errors
    /// When the system gives no further handles to the socket.
    pub fn split(self) -> io::Result<(TlsReader, TlsWriter, TlsInterrupt)> {
        dure_hub_protocol::tls::split(self.0)
    }
}

impl Read for TimedStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Write for TimedStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Read for HubStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Write for HubStream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Ends a connection that another thread waits on.
pub struct Closer(TcpStream);

impl Closer {
    /// The waiting read ends. False when the connection was over already.
    pub fn close(&self) -> bool {
        end_connection(&self.0).is_ok()
    }
}

/// The fingerprint of the one certificate a hub is trusted by.
///
/// A value of this type has a fingerprint's shape, so nothing can dial with a
/// pin that would compare against nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubPin(String);

impl HubPin {
    /// # Errors
    /// [`HubClientError::UnusablePin`] when `fingerprint` does not have the
    /// shape `dure_hub_protocol::fingerprint` gives one.
    pub fn new(fingerprint: impl Into<String>) -> Result<Self, HubClientError> {
        let fingerprint = fingerprint.into();
        if fingerprint::is_fingerprint(&fingerprint) {
            Ok(Self(fingerprint))
        } else {
            Err(HubClientError::UnusablePin)
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A TLS 1.3 session over `transport` with the hub `pin` names.
///
/// The handshake is finished here. rustls would otherwise run it at the first
/// read or write, and another machine's certificate would surface there as an
/// I/O error, which reads as a lost network.
///
/// TLS 1.3 only. Every hub speaks it, and a credential bound to this session
/// (`TimedStream::session_value`) needs it.
///
/// # Errors
/// [`HubClientError::NotThisHub`] when TLS refused the other side,
/// [`HubClientError::Unreachable`] when the bytes stopped.
pub fn attach_tls(transport: TimedSocket, pin: &HubPin) -> Result<TimedStream, HubClientError> {
    let connection = ClientConnection::new(Arc::new(client_config(pin)?), placeholder_name())
        .map_err(|error| HubClientError::Protocol(error.to_string()))?;
    let mut stream = StreamOwned::new(connection, transport);
    while stream.conn.is_handshaking() {
        stream
            .conn
            .complete_io(&mut stream.sock)
            .map_err(|error| classify_handshake(&error))?;
    }
    Ok(TimedStream(stream))
}

fn client_config(pin: &HubPin) -> Result<ClientConfig, HubClientError> {
    // Named rather than taken from the process, whose other TLS clients may
    // have installed another provider or none.
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = PinnedCertificate {
        pin: pin.clone(),
        provider: Arc::clone(&provider),
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| HubClientError::Protocol(error.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.enable_sni = false;
    Ok(config)
}

/// The name rustls asks for. It decides nothing here: the verifier reads no
/// name, and it is not sent.
fn placeholder_name() -> ServerName<'static> {
    ServerName::try_from("hub.invalid").expect("a constant DNS name")
}

/// Whether the handshake failed because of who answered, or because the bytes
/// stopped.
fn classify_handshake(error: &io::Error) -> HubClientError {
    // rustls puts its own error inside an `InvalidData` I/O error. A socket
    // never fails with that kind.
    if error.kind() == io::ErrorKind::InvalidData {
        HubClientError::NotThisHub(error.to_string())
    } else {
        HubClientError::Unreachable(error.to_string())
    }
}

/// Accepts the pinned certificate and no other.
///
/// The fingerprint is the whole identity. Names and dates are not read: there
/// is no authority to have checked either, a hub's addresses change, and an
/// expiry nobody can renew would only cut people off from their own hub.
#[derive(Debug)]
struct PinnedCertificate {
    pin: HubPin,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedCertificate {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        // A hub presents one self-signed certificate. Whoever sends a chain is
        // not a hub, even when the first certificate is the hub's.
        if !intermediates.is_empty() {
            return Err(rustls::Error::General(
                "a hub presents one certificate, not a chain".into(),
            ));
        }
        if !fingerprint::matches(end_entity, self.pin.as_str()) {
            return Err(rustls::Error::General(
                "the certificate is not the pinned one".into(),
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(PeerIncompatible::ServerTlsVersionIsDisabledByOurConfig.into())
    }

    // A certificate is public. This signature is what shows the other side
    // holds its key.
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const HUB: &[u8] = b"the hub's certificate";

    fn verify(presented: &[u8], intermediates: &[CertificateDer<'static>]) -> bool {
        PinnedCertificate {
            pin: HubPin::new(fingerprint::of_der(HUB)).expect("a fingerprint"),
            provider: Arc::new(rustls::crypto::ring::default_provider()),
        }
        .verify_server_cert(
            &CertificateDer::from(presented),
            intermediates,
            &placeholder_name(),
            &[],
            UnixTime::since_unix_epoch(Duration::from_secs(1_800_000_000)),
        )
        .is_ok()
    }

    #[test]
    fn only_the_pinned_certificate_is_accepted() {
        assert!(verify(HUB, &[]));
        assert!(!verify(b"someone else's certificate", &[]));
    }

    #[test]
    fn a_chain_is_refused_even_when_its_first_certificate_is_the_pinned_one() {
        let intermediate = CertificateDer::from(b"an intermediate".as_slice());
        assert!(!verify(HUB, &[intermediate]));
    }

    /// An empty or cut-off value must not become a pin: a client holding one
    /// would compare against nothing.
    #[test]
    fn a_value_that_is_not_a_fingerprint_is_no_pin() {
        for broken in ["", "SHA256:", "SHA256:abc", "not a fingerprint"] {
            assert_eq!(
                HubPin::new(broken),
                Err(HubClientError::UnusablePin),
                "{broken}"
            );
        }
    }
}
