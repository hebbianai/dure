use std::sync::{Arc, LazyLock};
use std::time::{SystemTime, UNIX_EPOCH};

use dure_team::identity::{IdentityKeys, KeyUnavailable, PublicKey, Signature, SigningInput};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};

/// The time, in Unix milliseconds, as this host reads it.
pub(crate) type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// This computer's wall clock. A time before 1970 reads as 0, one past what
/// fits as the last that does.
pub(crate) fn system_clock() -> Clock {
    Arc::new(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
            })
    })
}

/// What checks the signatures members send: Ed25519 with `ring`, the one
/// implementation the contract names (D0 1.1). A host holds no member's
/// private key, so it signs nothing.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct HostKeys;

impl IdentityKeys for HostKeys {
    fn verify(&self, key: &PublicKey, input: &SigningInput, signature: &Signature) -> bool {
        holds(key, input.as_bytes(), signature)
    }

    fn sign(&self, _key: &PublicKey, _input: &SigningInput) -> Result<Signature, KeyUnavailable> {
        Err(KeyUnavailable)
    }
}

/// A key that belongs to nobody the host knows, checked where none is on
/// record so that a hello takes the same work whether or not it names one:
/// a real Ed25519 key, so its check goes as far as any other's. Its private
/// half is no secret, and no device or invite is ever given it.
pub(crate) fn stand_in() -> PublicKey {
    static KEY: LazyLock<PublicKey> = LazyLock::new(|| {
        let pair =
            Ed25519KeyPair::from_seed_unchecked(&[0x5a; 32]).expect("any 32 bytes are a seed");
        let public: [u8; 32] = pair
            .public_key()
            .as_ref()
            .try_into()
            .expect("an Ed25519 public key is 32 bytes");
        PublicKey::from_bytes(public).expect("a key made from a seed is a key")
    });
    *KEY
}

/// Whether `signature` is Ed25519's over `message` by the holder of `key`.
/// A [`PublicKey`] is never of small order nor spelled other than the one
/// canonical way, under which plain Ed25519 takes signatures anybody can
/// make: that is refused before a key gets here.
pub(crate) fn holds(key: &PublicKey, message: &[u8], signature: &Signature) -> bool {
    UnparsedPublicKey::new(&ED25519, key.as_bytes())
        .verify(message, signature.as_bytes())
        .is_ok()
}
