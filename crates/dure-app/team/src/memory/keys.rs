//! What a host in memory checks signatures with.

use std::fmt;
use std::sync::Arc;

use crate::identity::{IdentityKeys, KeyUnavailable, PublicKey, Signature, SigningInput};

/// Keys that check nothing and sign nothing: no signature holds. It is what
/// a host has until a test hands it something better, so that one that was
/// handed nothing believes nobody.
#[derive(Clone, Copy, Debug)]
pub struct NoKeys;

impl IdentityKeys for NoKeys {
    fn verify(&self, _: &PublicKey, _: &SigningInput, _: &Signature) -> bool {
        false
    }

    fn sign(&self, _: &PublicKey, _: &SigningInput) -> Result<Signature, KeyUnavailable> {
        Err(KeyUnavailable)
    }
}

/// The keys a host in memory was handed.
#[derive(Clone)]
pub(super) struct Handed(pub(super) Arc<dyn IdentityKeys + Send + Sync>);

impl fmt::Debug for Handed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Handed(..)")
    }
}
