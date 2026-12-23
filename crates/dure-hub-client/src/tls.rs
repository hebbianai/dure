//! TLS end to end with the hub, trusting one certificate.

use crate::{HubClientError, TimedSocket};
use dure_hub_protocol::fingerprint;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, PeerIncompatible, SignatureScheme,
    StreamOwned,
};
use std::io;
use std::net::TcpStream;
use std::sync::Arc;

/// A TLS session with the pinned hub, past the deadline it was opened under
/// ([`crate::opened`]).
pub type HubStream = StreamOwned<ClientConnection, TcpStream>;

/// A TLS session with the pinned hub under a deadline: the one it was dialled
/// with until the hub acknowledges.
pub type TimedStream = StreamOwned<ClientConnection, TimedSocket>;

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
/// (the exporter value of `conn.export_keying_material`) needs it.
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
    Ok(stream)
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
