//! A hub behind a real relay, for tests of the client that reaches it.
//!
//! It registers with the relay and takes connections from it the way
//! `crates/dure-app/phone-hub/src/relay_dial.rs` does. What it says over TLS
//! is the test's.

use dure_hub_client::{HubAddress, HubPin};
use dure_hub_protocol::relay::{
    MAX_RELAY_FRAME_BYTES, RELAY_PROTOCOL_VERSION, RelayAnswer, RelayChallenge, RelayControlEvent,
    RelayHello, RelayProof, RelayRole, decode_nonce, encode_bytes, registration_transcript,
};
use dure_hub_protocol::{fingerprint, frame};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ServerConfig, ServerConnection, StreamOwned, SupportedProtocolVersion};
use std::io::{self, Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

pub const SERVER_ID: &str = "server-1";

/// Allow twelve bytes to arrive before the deadline, fewer than even the
/// relay's introduction. A single read still makes progress well within it.
pub const DRIP: Duration = Duration::from_millis(125);
pub const BUDGET: Duration = DRIP.saturating_mul(12);

pub type Served = StreamOwned<ServerConnection, TcpStream>;

/// A relay on a loopback port of its own.
pub fn start_relay() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback port");
    let endpoint = listener.local_addr().expect("bound").to_string();
    let relay = Arc::new(dure_relay::Relay::new());
    thread::spawn(move || dure_relay::serve(&listener, &relay));
    endpoint
}

/// A relay whose answers can be slowed down. It passes one client's bytes to
/// and from a real relay.
pub struct SlowRelay {
    pub endpoint: String,
    /// Milliseconds before each byte to the client. Zero passes them on as
    /// they come.
    pause: Arc<AtomicU64>,
}

impl SlowRelay {
    pub fn in_front_of(relay_endpoint: &str) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback port");
        let endpoint = listener.local_addr().expect("bound").to_string();
        let relay = relay_endpoint.to_string();
        let pause = Arc::new(AtomicU64::new(0));
        let pace = Arc::clone(&pause);
        thread::spawn(move || {
            let (client, _) = listener.accept().expect("a client");
            let relay = TcpStream::connect(relay).expect("the relay");
            let mut from_client = client.try_clone().expect("a second handle");
            let mut to_relay = relay.try_clone().expect("a second handle");
            thread::spawn(move || io::copy(&mut from_client, &mut to_relay));
            // Ends when either side is gone.
            let _ = drip(relay, client, &pace);
        });
        Self { endpoint, pause }
    }

    /// From now on one byte reaches the client every `pause`.
    pub fn slow_down(&self, pause: Duration) {
        let pause = u64::try_from(pause.as_millis()).expect("short enough");
        self.pause.store(pause, Ordering::SeqCst);
    }
}

fn drip(mut relay: TcpStream, mut client: TcpStream, pause: &AtomicU64) -> io::Result<()> {
    let mut byte = [0];
    loop {
        relay.read_exact(&mut byte)?;
        thread::sleep(Duration::from_millis(pause.load(Ordering::SeqCst)));
        client.write_all(&byte)?;
    }
}

/// A certificate and the key it was made from.
pub struct Identity {
    pub certificate: CertificateDer<'static>,
    key: Vec<u8>,
}

impl Identity {
    pub fn generate() -> Self {
        let made = rcgen::generate_simple_self_signed(vec!["hub.invalid".to_string()])
            .expect("a certificate");
        Self {
            certificate: made.cert.der().clone(),
            key: made.signing_key.serialize_der(),
        }
    }

    pub fn pin(&self) -> HubPin {
        HubPin::new(fingerprint::of_der(&self.certificate)).expect("a fingerprint")
    }

    /// The hub's TLS configuration (`phone-hub/src/listener.rs`), with the
    /// versions a test chooses.
    pub fn serving(&self, versions: &[&'static SupportedProtocolVersion]) -> ServerConfig {
        self.presenting(&self.certificate, versions)
    }

    /// This key under `certificate`, which may be another's: a copy of a
    /// hub's certificate is all that someone without its key can present.
    pub fn presenting(
        &self,
        certificate: &CertificateDer<'static>,
        versions: &[&'static SupportedProtocolVersion],
    ) -> ServerConfig {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.clone()));
        let key = provider
            .key_provider
            .load_private_key(key)
            .expect("a signing key");
        ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(versions)
            .expect("versions")
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Always(Arc::new(CertifiedKey::new(
                vec![certificate.clone()],
                key,
            )))))
    }
}

/// Presents one certificate without checking that the key is its own, as
/// `with_single_cert` would.
#[derive(Debug)]
struct Always(Arc<CertifiedKey>);

impl ResolvesServerCert for Always {
    fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        assert_eq!(client_hello.server_name(), None, "a client sends no name");
        Some(Arc::clone(&self.0))
    }
}

/// A hub registered as [`SERVER_ID`]. It leaves the relay when dropped.
pub struct Hub {
    control: TcpStream,
    pub address: HubAddress,
}

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = self.control.shutdown(Shutdown::Both);
    }
}

impl Hub {
    /// Register `identity` and hand each connection to `serve` over
    /// `tls`. It is registered when this returns.
    pub fn start(
        relay_endpoint: &str,
        identity: &Identity,
        tls: ServerConfig,
        serve: impl Fn(Served) + Send + Sync + 'static,
    ) -> Self {
        let control = register(relay_endpoint, identity);
        let mut events = control.try_clone().expect("a second handle");
        let relay = relay_endpoint.to_string();
        let tls = Arc::new(tls);
        let serve = Arc::new(serve);
        thread::spawn(move || {
            while let Ok(event) = frame::read(&mut events, MAX_RELAY_FRAME_BYTES) {
                let RelayControlEvent::Incoming { connection_id } = event else {
                    continue;
                };
                let data = open_data(&relay, connection_id);
                let connection = ServerConnection::new(Arc::clone(&tls)).expect("a TLS server");
                let serve = Arc::clone(&serve);
                thread::spawn(move || serve(StreamOwned::new(connection, data)));
            }
        });
        Self {
            control,
            address: HubAddress {
                relay_endpoint: relay_endpoint.to_string(),
                server_id: SERVER_ID.to_string(),
                pin: identity.pin(),
            },
        }
    }
}

fn register(relay_endpoint: &str, identity: &Identity) -> TcpStream {
    let mut control = greet_relay(relay_endpoint, RelayRole::HubControl, None);
    let challenge: RelayChallenge = read(&mut control);
    let nonce = decode_nonce(&challenge.nonce).expect("a nonce");
    let random = SystemRandom::new();
    let signature =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &identity.key, &random)
            .expect("the certificate's key")
            .sign(&random, &registration_transcript(SERVER_ID, &nonce))
            .expect("a signature");
    write(
        &mut control,
        &RelayProof {
            certificate_der: encode_bytes(&identity.certificate),
            signature: encode_bytes(signature.as_ref()),
        },
    );
    let registered: RelayControlEvent = read(&mut control);
    assert_eq!(registered, RelayControlEvent::Registered);
    control
}

fn open_data(relay_endpoint: &str, connection_id: String) -> TcpStream {
    let mut data = greet_relay(relay_endpoint, RelayRole::HubData, Some(connection_id));
    let paired: RelayAnswer = read(&mut data);
    assert_eq!(paired, RelayAnswer::Paired);
    data
}

fn greet_relay(relay_endpoint: &str, role: RelayRole, connection_id: Option<String>) -> TcpStream {
    let mut stream = TcpStream::connect(relay_endpoint).expect("the relay");
    write(
        &mut stream,
        &RelayHello {
            relay_protocol_version: RELAY_PROTOCOL_VERSION,
            role,
            server_id: SERVER_ID.to_string(),
            connection_id,
        },
    );
    stream
}

fn write(stream: &mut TcpStream, document: &impl serde::Serialize) {
    let framed = frame::encode(document, MAX_RELAY_FRAME_BYTES).expect("encodes");
    stream.write_all(&framed).expect("written");
}

fn read<T: serde::de::DeserializeOwned>(stream: &mut TcpStream) -> T {
    frame::read(stream, MAX_RELAY_FRAME_BYTES).expect("the relay's answer")
}
