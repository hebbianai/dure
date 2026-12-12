//! A scripted device: the client end of a team connection, under a script's
//! control.
//!
//! It dials the relay, pins the host and greets it, as a member's app does
//! with `dure-hub-client`. Unlike that client it sends whatever it is given (a
//! team hello over TLS 1.2, a token that names another device, a connection
//! that never says hello) and keeps every frame the host writes with the way
//! the session ended. The host's silence is a TLS `close_notify` before any
//! frame, the ack included (contract 3.4 and 9.4).

use crate::credential::{Credential, EXPORTER_LABEL, SessionFacts};
use crate::frames::Frame;
use crate::line::{End, Line};
use crate::socket::Socket;
use dure_hub_client::HubAddress;
use dure_hub_protocol::fingerprint;
use dure_hub_protocol::frame::{self, MAX_HELLO_BYTES};
use dure_hub_protocol::hello::{self, HubRequest};
use dure_hub_protocol::relay::{
    MAX_RELAY_FRAME_BYTES, RELAY_PROTOCOL_VERSION, RelayAnswer, RelayHello, RelayRole,
    RelayUnavailable,
};
use dure_hub_protocol::team::MAX_TEAM_PAGE_BYTES;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned,
    SupportedProtocolVersion,
};
use std::io::{self, Write as _};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

/// How a call ended before or instead of a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The relay answered and did not join this connection to the host.
    Relay(RelayUnavailable),
    /// The relay could not be reached, or said nothing in time.
    Unreachable(String),
    /// What answered is not the pinned host.
    NotThisHost(String),
    /// The pinned host ended the session with `close_notify` before writing
    /// any frame, not even the acknowledgement.
    Silence,
    /// The session ended after at least one frame, in the way given.
    After(End),
}

/// A device that dials one host.
pub struct Device {
    address: HubAddress,
    versions: Vec<&'static SupportedProtocolVersion>,
}

impl Device {
    /// A device that speaks TLS 1.3, as every team client must.
    #[must_use]
    pub fn new(address: &HubAddress) -> Self {
        Self::speaking(address, &[&rustls::version::TLS13])
    }

    /// A device that offers only `versions`.
    #[must_use]
    pub fn speaking(address: &HubAddress, versions: &[&'static SupportedProtocolVersion]) -> Self {
        Self {
            address: address.clone(),
            versions: versions.to_vec(),
        }
    }

    /// A TLS session with the pinned host, before the hello.
    ///
    /// # Errors
    /// How the dial ended instead.
    pub fn connect(&self, wait: Duration) -> Result<Connected, Ending> {
        let socket = dial_relay(&self.address.relay_endpoint, &self.address.server_id, wait)?;
        let connection = ClientConnection::new(self.tls(), placeholder_name())
            .map_err(|error| Ending::Unreachable(error.to_string()))?;
        let mut tls = StreamOwned::new(connection, Socket(socket));
        while tls.conn.is_handshaking() {
            if let Err(error) = tls.conn.complete_io(&mut tls.sock) {
                return Err(if error.kind() == io::ErrorKind::InvalidData {
                    Ending::NotThisHost(error.to_string())
                } else {
                    Ending::Unreachable(error.to_string())
                });
            }
        }
        Ok(Connected {
            line: Line::new(tls),
            fingerprint: self.address.pin.as_str().to_string(),
            frames: 0,
        })
    }

    /// One call: connect, greet with `credential`'s token for `request` in
    /// `organization_id`, write `frames`, and read until the host ends the
    /// session.
    #[must_use]
    pub fn call(
        &self,
        credential: &dyn Credential,
        organization_id: &str,
        request: &HubRequest,
        frames: &[Frame],
        wait: Duration,
    ) -> Transcript {
        self.call_with(
            |facts| credential.token(facts),
            organization_id,
            request,
            frames,
            wait,
        )
    }

    /// [`Self::call`] with a token made from the session by `token`.
    #[must_use]
    pub fn call_with(
        &self,
        token: impl FnOnce(&SessionFacts) -> String,
        organization_id: &str,
        request: &HubRequest,
        frames: &[Frame],
        wait: Duration,
    ) -> Transcript {
        let mut transcript = Transcript::default();
        let mut connected = match self.connect(wait) {
            Ok(connected) => connected,
            Err(ending) => {
                transcript.ending = ending;
                return transcript;
            }
        };
        let token = token(&connected.facts(organization_id));
        match connected.greet(&token, request.clone(), wait) {
            Ok(device_id) => transcript.acked = Some(device_id),
            Err(ending) => {
                transcript.ending = ending;
                return transcript;
            }
        }
        for frame in frames {
            if let Err(end) = connected.line().write(&frame.bytes, MAX_TEAM_PAGE_BYTES) {
                transcript.ending = Ending::After(end);
                return transcript;
            }
        }
        loop {
            match connected.read(wait) {
                Ok(frame) => transcript.frames.push(frame),
                Err(ending) => {
                    transcript.ending = ending;
                    return transcript;
                }
            }
        }
    }

    fn tls(&self) -> Arc<ClientConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = Pinned {
            fingerprint: self.address.pin.as_str().to_string(),
            provider: Arc::clone(&provider),
        };
        let mut config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&self.versions)
            .expect("supported versions")
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(verifier))
            .with_no_client_auth();
        config.enable_sni = false;
        Arc::new(config)
    }
}

/// Every frame one call read, and how it ended.
#[derive(Clone, Debug, PartialEq)]
pub struct Transcript {
    /// The device id the host acknowledged, if it did.
    pub acked: Option<String>,
    pub frames: Vec<Frame>,
    pub ending: Ending,
}

impl Default for Transcript {
    fn default() -> Self {
        Self {
            acked: None,
            frames: Vec::new(),
            ending: Ending::Silence,
        }
    }
}

impl Transcript {
    /// The host's silence: not one byte the client could act on.
    #[must_use]
    pub fn is_silence(&self) -> bool {
        self.acked.is_none() && self.frames.is_empty() && self.ending == Ending::Silence
    }

    /// Not one byte either, and no word of the host's: the connection was lost
    /// after the hello, as the network could lose it.
    #[must_use]
    pub fn is_cut(&self) -> bool {
        self.acked.is_none()
            && self.frames.is_empty()
            && matches!(self.ending, Ending::After(End::Lost(_)))
    }

    /// The code of the refusal the host ended with, if it refused.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        self.frames.iter().find_map(Frame::refusal)
    }

    /// The frames' names in order, for a report.
    #[must_use]
    pub fn summary(&self) -> String {
        let names: Vec<_> = self
            .frames
            .iter()
            .map(|frame| match frame.refusal() {
                Some(code) => format!("refused {code}"),
                None => frame.name().unwrap_or("?").to_string(),
            })
            .collect();
        format!(
            "ack {:?}, frames [{}], ended {:?}",
            self.acked,
            names.join(", "),
            self.ending
        )
    }
}

/// A TLS session with the pinned host.
pub struct Connected {
    line: Line<ClientConnection>,
    fingerprint: String,
    /// Frames read so far, the acknowledgement included.
    frames: usize,
}

impl Connected {
    /// What a credential signs on this session for `organization_id`.
    ///
    /// TLS 1.2 has an exporter too, so a device can sign a hello on such a
    /// session; a host must still say nothing to it (contract 3.4).
    #[must_use]
    pub fn facts(&self, organization_id: &str) -> SessionFacts {
        let exporter = self
            .line
            .connection()
            .export_keying_material([0; 32], EXPORTER_LABEL, None)
            .unwrap_or([0; 32]);
        SessionFacts {
            exporter,
            organization_id: organization_id.to_string(),
            host_fingerprint: self.fingerprint.clone(),
        }
    }

    /// Say hello with `token` and `request`, and read the acknowledgement.
    ///
    /// # Errors
    /// [`Ending::Silence`] when the host closed without a word, otherwise how
    /// the session ended.
    pub fn greet(
        &mut self,
        token: &str,
        request: HubRequest,
        wait: Duration,
    ) -> Result<String, Ending> {
        let greeting = hello::encode_hello_for(token, request)
            .map_err(|error| Ending::After(End::Broken(error.to_string())))?;
        self.line
            .write_raw(&greeting)
            .map_err(|end| self.ended(end))?;
        let bytes = self
            .line
            .read(MAX_HELLO_BYTES, wait)
            .map_err(|end| self.ended(end))?;
        self.frames += 1;
        let ack: hello::HubHelloAck = serde_json::from_slice(&bytes)
            .map_err(|error| Ending::After(End::Broken(error.to_string())))?;
        Ok(ack.device_id)
    }

    /// The next frame, read with the largest bound a frame has.
    ///
    /// # Errors
    /// How the session ended.
    pub fn read(&mut self, wait: Duration) -> Result<Frame, Ending> {
        self.poll(wait)?.ok_or(Ending::After(End::TimedOut))
    }

    /// The next frame if one comes within `wait`.
    ///
    /// # Errors
    /// How the session ended.
    pub fn poll(&mut self, wait: Duration) -> Result<Option<Frame>, Ending> {
        match self.line.poll(MAX_TEAM_PAGE_BYTES, wait) {
            Ok(Some(bytes)) => {
                self.frames += 1;
                Ok(Some(Frame::read(bytes)))
            }
            Ok(None) => Ok(None),
            Err(end) => Err(self.ended(end)),
        }
    }

    #[must_use]
    pub fn line(&mut self) -> &mut Line<ClientConnection> {
        &mut self.line
    }

    fn ended(&self, end: End) -> Ending {
        if self.frames == 0 && end == End::Closed {
            Ending::Silence
        } else {
            Ending::After(end)
        }
    }
}

/// A socket the relay joined to the host registered as `server_id`.
///
/// # Errors
/// The relay's own reason when it answered and joined nothing.
pub fn dial_relay(
    relay_endpoint: &str,
    server_id: &str,
    wait: Duration,
) -> Result<TcpStream, Ending> {
    let unreachable = |error: &dyn std::fmt::Display| Ending::Unreachable(error.to_string());
    let mut socket = TcpStream::connect(relay_endpoint).map_err(|error| unreachable(&error))?;
    socket
        .set_read_timeout(Some(wait))
        .and_then(|()| socket.set_write_timeout(Some(wait)))
        .map_err(|error| unreachable(&error))?;
    let greeting = frame::encode(
        &RelayHello {
            relay_protocol_version: RELAY_PROTOCOL_VERSION,
            role: RelayRole::Client,
            server_id: server_id.to_string(),
            connection_id: None,
        },
        MAX_RELAY_FRAME_BYTES,
    )
    .map_err(|error| unreachable(&error))?;
    socket
        .write_all(&greeting)
        .map_err(|error| unreachable(&error))?;
    match frame::read(&mut socket, MAX_RELAY_FRAME_BYTES) {
        Ok(RelayAnswer::Paired) => Ok(socket),
        Ok(RelayAnswer::Unavailable { reason }) => Err(Ending::Relay(reason)),
        Err(error) => Err(unreachable(&error)),
    }
}

fn placeholder_name() -> ServerName<'static> {
    ServerName::try_from("hub.invalid").expect("a constant DNS name")
}

/// Accepts the pinned certificate and no other, under either TLS version.
#[derive(Debug)]
struct Pinned {
    fingerprint: String,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if fingerprint::matches(end_entity, &self.fingerprint) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "the certificate is not the pinned one".to_string(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            certificate,
            signature,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}
