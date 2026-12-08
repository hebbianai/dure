//! Keys for tests, with no cryptography.

use std::collections::BTreeSet;

use dure_team::identity::{IdentityKeys, KeyUnavailable, PublicKey, Signature, SigningInput};
use sha2::{Digest, Sha256};

/// A keystore that signs for the keys it holds and for no other. Anyone who
/// knows a public key could forge its signature, so this lives with the
/// tests, where no build can use it.
#[derive(Clone, Debug, Default)]
pub struct TestKeys(BTreeSet<PublicKey>);

impl TestKeys {
    /// The key that goes by `name`, held here from now on.
    pub fn make(&mut self, name: &str) -> PublicKey {
        let key = Self::public(name);
        self.0.insert(key);
        key
    }

    /// The public half of the key that goes by `name`, wherever it is held.
    pub fn public(name: &str) -> PublicKey {
        PublicKey::from_bytes(Sha256::digest(name).into()).expect("a key like any other")
    }
}

fn signature(key: &PublicKey, input: &SigningInput) -> Signature {
    let half = |side: u8| {
        Sha256::new()
            .chain_update([side])
            .chain_update(key.as_bytes())
            .chain_update(input.as_bytes())
            .finalize()
    };
    let mut bytes = [0; 64];
    bytes[..32].copy_from_slice(&half(0));
    bytes[32..].copy_from_slice(&half(1));
    Signature::new(bytes)
}

impl IdentityKeys for TestKeys {
    fn verify(&self, key: &PublicKey, input: &SigningInput, offered: &Signature) -> bool {
        &signature(key, input) == offered
    }

    fn sign(&self, key: &PublicKey, input: &SigningInput) -> Result<Signature, KeyUnavailable> {
        if self.0.contains(key) {
            Ok(signature(key, input))
        } else {
            Err(KeyUnavailable)
        }
    }
}
