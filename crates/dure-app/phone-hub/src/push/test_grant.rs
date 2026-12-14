//! A phone's push key for tests: real P-256 grants over the claims a phone
//! signs (`mobile/src-tauri/src/push_key.rs`), so a test hands the hub what a
//! phone would and the native contract can take it to the real service.

use dure_hub_protocol::push::{
    PUSH_GRANT_VERSION, PushGrant, PushGrantClaims, PushSubscription, grant_signing_input,
};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair as _};

/// A test phone's per-install push key.
pub struct TestPhoneKey {
    pair: EcdsaKeyPair,
    rng: SystemRandom,
}

impl Default for TestPhoneKey {
    fn default() -> Self {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
            .expect("a P-256 key is generated");
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
            .expect("the generated key reads back");
        Self { pair, rng }
    }
}

impl TestPhoneKey {
    /// A grant for `subscription` from the computer pinned as `hub`, at
    /// `epoch`, from `issued_at` until `expires_at` (Unix seconds).
    #[must_use]
    pub fn grant(
        &self,
        hub: &str,
        subscription: &PushSubscription,
        epoch: u64,
        issued_at: u64,
        expires_at: u64,
    ) -> PushGrant {
        let claims = PushGrantClaims {
            version: PUSH_GRANT_VERSION,
            token: subscription.token.clone(),
            environment: subscription.environment,
            hub: hub.to_owned(),
            preference: subscription.preference,
            epoch,
            issued_at,
            expires_at,
            nonce: None,
        }
        .to_canonical_bytes();
        let signature = self
            .pair
            .sign(&self.rng, &grant_signing_input(&claims))
            .expect("the grant is signed");
        PushGrant::new(
            self.pair.public_key().as_ref().to_vec(),
            claims,
            signature.as_ref().to_vec(),
        )
        .expect("a grant of this shape")
    }

    /// The public key, an uncompressed P-256 point, as a grant carries it.
    #[must_use]
    pub fn public_point(&self) -> Vec<u8> {
        self.pair.public_key().as_ref().to_vec()
    }
}
