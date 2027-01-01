//! A phone for tests of the hub's hosts.
//!
//! It reaches a hub the way a paired phone does: through the relay, with the
//! hub's certificate pinned, one request per connection, with a device token.
//! The hub's own tests and a host's tests (the backend's) both use it, so a
//! host is checked against one phone.

use dure_hub_protocol::frame::{self, FrameError, MAX_CATALOG_BYTES};
use dure_hub_protocol::hello::{self, HubRequest};
use dure_hub_protocol::relay::{
    MAX_RELAY_FRAME_BYTES, RELAY_PROTOCOL_VERSION, RelayAnswer, RelayHello, RelayRole,
};
use std::io::Write as _;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

/// The phone's end of one request.
pub type PhoneStream = rustls::StreamOwned<rustls::ClientConnection, TcpStream>;

/// Wait until the relay has taken `link`'s registration, so a phone reaches it.
///
/// # Panics
///
/// When that takes longer than ten seconds.
pub fn wait_registered(link: &crate::relay_dial::RelayLink) {
    for _ in 0..200 {
        if link.status().registered {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the link never registered: {:?}", link.status());
}

/// A connection through the relay to the hub registered as `server_id`.
pub fn through_relay(relay_endpoint: &str, server_id: &str) -> Result<TcpStream, String> {
    let mut phone = TcpStream::connect(relay_endpoint).map_err(|error| error.to_string())?;
    phone
        .set_read_timeout(Some(Duration::from_secs(20)))
        .map_err(|error| error.to_string())?;
    pair(&mut phone, server_id)?;
    Ok(phone)
}

pub(crate) fn pair(
    phone: &mut (impl std::io::Read + std::io::Write),
    server_id: &str,
) -> Result<(), String> {
    let hello = frame::encode(
        &RelayHello {
            relay_protocol_version: RELAY_PROTOCOL_VERSION,
            role: RelayRole::Client,
            server_id: server_id.to_string(),
            connection_id: None,
        },
        MAX_RELAY_FRAME_BYTES,
    )
    .map_err(|error| error.to_string())?;
    phone
        .write_all(&hello)
        .and_then(|()| phone.flush())
        .map_err(|error| error.to_string())?;
    match frame::read::<RelayAnswer, _>(phone, MAX_RELAY_FRAME_BYTES) {
        Ok(RelayAnswer::Paired) => Ok(()),
        other => Err(format!("the relay did not pair this phone: {other:?}")),
    }
}

/// Send `request` with `token` to the hub pinned as `fingerprint`, and
/// return the stream once the hub acknowledged the device.
pub fn ask(
    relay_endpoint: &str,
    server_id: &str,
    fingerprint: &str,
    token: &str,
    request: HubRequest,
) -> Result<(hello::HubHelloAck, PhoneStream), String> {
    let mut tls = pinned(through_relay(relay_endpoint, server_id)?, fingerprint);
    let greeting =
        hello::encode_phone_hello_for(token, request).map_err(|error| error.to_string())?;
    tls.write_all(&greeting)
        .and_then(|()| tls.flush())
        .map_err(|error| error.to_string())?;
    let ack = hello::read_ack(&mut tls).map_err(|error| error.to_string())?;
    Ok((ack, tls))
}

/// The next document the hub wrote.
pub fn answer<T: serde::de::DeserializeOwned>(stream: &mut PhoneStream) -> Result<T, FrameError> {
    frame::read(stream, MAX_CATALOG_BYTES)
}

/// TLS over `transport`, trusting only the certificate `pin` names.
///
/// 폰 쪽 검증자와 같은 판단을 하는 최소 클라이언트. `mobile/src-tauri` 를 여기서
/// 링크할 수는 없다(허브가 폰 앱에 의존하게 된다). 지문 비교는 두 쪽 모두
/// `dure_hub_protocol::fingerprint` 를 부르므로 규칙 자체는 한 벌이다.
pub fn pinned(transport: TcpStream, pin: &str) -> PhoneStream {
    pinned_over(transport, pin, rustls::DEFAULT_VERSIONS)
}

/// [`pinned`], offering only `versions` of TLS.
pub fn pinned_over<S: std::io::Read + std::io::Write>(
    transport: S,
    pin: &str,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> rustls::StreamOwned<rustls::ClientConnection, S> {
    #[derive(Debug)]
    struct Pinned {
        fingerprint: String,
        provider: Arc<rustls::crypto::CryptoProvider>,
    }

    impl rustls::client::danger::ServerCertVerifier for Pinned {
        fn verify_server_cert(
            &self,
            end_entity: &rustls::pki_types::CertificateDer<'_>,
            _intermediates: &[rustls::pki_types::CertificateDer<'_>],
            _server_name: &rustls::pki_types::ServerName<'_>,
            _ocsp: &[u8],
            _now: rustls::pki_types::UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            if dure_hub_protocol::fingerprint::matches(end_entity.as_ref(), &self.fingerprint) {
                Ok(rustls::client::danger::ServerCertVerified::assertion())
            } else {
                Err(rustls::Error::General("지문이 다르다".into()))
            }
        }

        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &rustls::pki_types::CertificateDer<'_>,
            dss: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls12_signature(
                message,
                cert,
                dss,
                &self.provider.signature_verification_algorithms,
            )
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &rustls::pki_types::CertificateDer<'_>,
            dss: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls13_signature(
                message,
                cert,
                dss,
                &self.provider.signature_verification_algorithms,
            )
        }

        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            self.provider
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_protocol_versions(versions)
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned {
            fingerprint: pin.to_string(),
            provider,
        }))
        .with_no_client_auth();
    let connection = rustls::ClientConnection::new(
        Arc::new(config),
        rustls::pki_types::ServerName::try_from("hub.invalid").unwrap(),
    )
    .unwrap();
    rustls::StreamOwned::new(connection, transport)
}
