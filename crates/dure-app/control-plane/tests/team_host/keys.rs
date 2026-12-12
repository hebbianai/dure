//! The keys of everyone in a scenario, and what their devices prove
//! themselves with.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use dure_team::id::{DeviceId, OrgId, PrincipalId};
use dure_team::identity::{
    Credential, HostFingerprint, IdentityKeys, KeyUnavailable, Opener, PublicKey, Session,
    Signature, SigningInput,
};
use dure_team_qa::SessionFacts;
use ring::signature::{Ed25519KeyPair, KeyPair as _};

/// Ed25519 keys by their public half. Each is new in a scenario and means
/// nothing outside it, so they need no randomness.
#[derive(Default)]
pub struct Keys(Mutex<BTreeMap<PublicKey, [u8; 32]>>);

impl Keys {
    pub fn make(&self) -> PublicKey {
        let mut keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let seed = [u8::try_from(keys.len() + 1).expect("a few keys"); 32];
        let pair = Ed25519KeyPair::from_seed_unchecked(&seed).expect("a seed");
        let public = pair.public_key().as_ref().try_into().expect("32 bytes");
        let key = PublicKey::from_bytes(public).expect("a key like any other");
        keys.insert(key, seed);
        key
    }

    /// What the holder of `key` sends to open one session as `opener`.
    pub fn token(&self, opener: Opener, session: &Session, key: &PublicKey) -> String {
        Credential::sign(opener, session, self, key)
            .expect("a key made here")
            .to_string()
    }
}

impl IdentityKeys for Keys {
    fn verify(&self, _: &PublicKey, _: &SigningInput, _: &Signature) -> bool {
        unreachable!("only the host checks")
    }

    fn sign(&self, key: &PublicKey, input: &SigningInput) -> Result<Signature, KeyUnavailable> {
        let keys = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let seed = keys.get(key).ok_or(KeyUnavailable)?;
        let pair = Ed25519KeyPair::from_seed_unchecked(seed).expect("a seed");
        let signature = pair.sign(input.as_bytes());
        Ok(Signature::new(
            signature.as_ref().try_into().expect("64 bytes"),
        ))
    }
}

/// One person and the one device they have.
#[derive(Clone)]
pub struct Party {
    pub principal: PrincipalId,
    pub device: DeviceId,
    pub person_key: PublicKey,
    pub device_key: PublicKey,
    pub keys: Arc<Keys>,
}

impl dure_team_qa::Credential for Party {
    fn device_id(&self) -> &str {
        self.device.as_str()
    }

    fn token(&self, facts: &SessionFacts) -> String {
        let session = Session {
            organization: OrgId::new(facts.organization_id.as_str()).expect("an id"),
            host: pinned(&facts.host_fingerprint),
            exported: facts.exporter,
        };
        let opener = Opener::Device(self.device.clone());
        self.keys.token(opener, &session, &self.device_key)
    }
}

/// The digest a host's fingerprint spells.
pub fn pinned(fingerprint: &str) -> HostFingerprint {
    let digest = fingerprint
        .strip_prefix(dure_hub_protocol::fingerprint::PREFIX)
        .and_then(|digest| STANDARD_NO_PAD.decode(digest).ok())
        .and_then(|digest| digest.try_into().ok());
    HostFingerprint::new(digest.expect("a SHA-256 digest"))
}
