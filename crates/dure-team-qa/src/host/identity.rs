//! A scripted host's certificate: what it registers with the relay and serves
//! TLS under, made as the hub makes its own.

use dure_hub_client::HubPin;
use dure_hub_protocol::fingerprint;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, SupportedProtocolVersion};
use std::sync::Arc;

pub struct HostIdentity {
    certificate: CertificateDer<'static>,
    /// PKCS#8, as rcgen writes it.
    key: Vec<u8>,
}

impl HostIdentity {
    /// A new self-signed certificate and its key.
    ///
    /// # Panics
    /// When the platform's random source fails.
    #[must_use]
    pub fn generate() -> Self {
        let made = rcgen::generate_simple_self_signed(vec!["hub.invalid".to_string()])
            .expect("a certificate");
        Self {
            certificate: made.cert.der().clone(),
            key: made.signing_key.serialize_der(),
        }
    }

    #[must_use]
    pub fn certificate(&self) -> &CertificateDer<'static> {
        &self.certificate
    }

    /// The fingerprint a device pins.
    #[must_use]
    pub fn fingerprint(&self) -> String {
        fingerprint::of_der(&self.certificate)
    }

    #[must_use]
    pub fn pin(&self) -> HubPin {
        HubPin::new(self.fingerprint()).expect("a fingerprint of a certificate")
    }

    /// The relay's registration proof: this key's signature over the
    /// transcript the relay asked for.
    ///
    /// # Panics
    /// When the key is not the one rcgen made.
    #[must_use]
    pub fn sign(&self, transcript: &[u8]) -> Vec<u8> {
        let random = SystemRandom::new();
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &self.key, &random)
            .expect("the certificate's key")
            .sign(&random, transcript)
            .expect("a signature")
            .as_ref()
            .to_vec()
    }

    /// The TLS configuration the hub serves, with the versions a script
    /// chooses.
    ///
    /// # Panics
    /// When `versions` is empty.
    #[must_use]
    pub fn serving(&self, versions: &[&'static SupportedProtocolVersion]) -> Arc<ServerConfig> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.clone()));
        let config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(versions)
            .expect("supported versions")
            .with_no_client_auth()
            .with_single_cert(vec![self.certificate.clone()], key)
            .expect("the certificate's own key");
        Arc::new(config)
    }
}
