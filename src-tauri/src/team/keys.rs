//! The two keys this device holds for one team organization, as Ed25519 with
//! `ring`, and the `IdentityKeys` port `dure-team` signs and verifies
//! through.
//!
//! A person key signs certificates and statements, a device key signs
//! credentials, attestations and messages (contract D0, section 2). Which
//! one signs what is decided by the input `dure-team` builds; this module
//! only keeps both and signs with the one it is asked for.

use std::fmt;

use dure_team::id::KeystoreClass;
use dure_team::identity::{IdentityKeys, KeyUnavailable, PublicKey, Signature, SigningInput};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use zeroize::Zeroizing;

use super::keystore::{Class, Keystore, KeystoreError};

/// A person key and a device key of one organization, kept in `keystore`.
///
/// It holds no private key in memory: each signature reads the one it needs
/// and lets it go, so a key deleted from the keystore stops signing at once.
#[derive(Clone, Debug)]
pub struct OrganizationKeys {
    keystore: Keystore,
    person: PublicKey,
    device: PublicKey,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeysError {
    /// The keys were kept under another keystore class than this build
    /// declares: by a release and now read by a development build, or the
    /// reverse. Reading them could make the system ask the person whether
    /// another program may use them, so they are not read at all.
    OtherClass,
    /// The system's random generator failed.
    Random,
    Keystore(KeystoreError),
}

impl fmt::Display for KeysError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OtherClass => formatter.write_str("the keys were made by another build of Dure"),
            Self::Random => formatter.write_str("the system's random generator failed"),
            Self::Keystore(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for KeysError {}

impl From<KeystoreError> for KeysError {
    fn from(error: KeystoreError) -> Self {
        Self::Keystore(error)
    }
}

impl OrganizationKeys {
    /// A new person key and device key, kept in `keystore`. Both are made or
    /// neither is kept.
    pub fn generate(keystore: &Keystore) -> Result<Self, KeysError> {
        let random = SystemRandom::new();
        let person = generate(keystore, &random)?;
        let device = generate(keystore, &random).inspect_err(|_| {
            // Unused, and nothing names it yet.
            let _ = keystore.remove(&person);
        })?;
        Ok(Self {
            keystore: keystore.clone(),
            person,
            device,
        })
    }

    /// The keys kept under `class` in `keystore`, as a record names them.
    /// Nothing is read until something is signed.
    pub fn open(
        keystore: &Keystore,
        class: &KeystoreClass,
        person: PublicKey,
        device: PublicKey,
    ) -> Result<Self, KeysError> {
        if Class::named(class) != Some(keystore.class()) {
            return Err(KeysError::OtherClass);
        }
        Ok(Self {
            keystore: keystore.clone(),
            person,
            device,
        })
    }

    pub fn person(&self) -> &PublicKey {
        &self.person
    }

    pub fn device(&self) -> &PublicKey {
        &self.device
    }

    /// The keystore class a device certificate declares for these keys.
    pub fn class(&self) -> KeystoreClass {
        self.keystore.class().name()
    }

    /// Deletes both private keys. Keys that are already gone are deleted.
    pub fn forget(self) -> Result<(), KeystoreError> {
        let person = self.keystore.remove(&self.person);
        self.keystore.remove(&self.device).and(person)
    }
}

impl IdentityKeys for OrganizationKeys {
    fn verify(&self, key: &PublicKey, input: &SigningInput, signature: &Signature) -> bool {
        verify(key, input.as_bytes(), signature)
    }

    fn sign(&self, key: &PublicKey, input: &SigningInput) -> Result<Signature, KeyUnavailable> {
        if *key != self.person && *key != self.device {
            return Err(KeyUnavailable);
        }
        let seed = self.keystore.read(key).map_err(|_| KeyUnavailable)?;
        sign(&seed, key, input.as_bytes()).ok_or(KeyUnavailable)
    }
}

/// Whether `signature` is Ed25519's over `message` by the holder of `key`.
pub fn verify(key: &PublicKey, message: &[u8], signature: &Signature) -> bool {
    UnparsedPublicKey::new(&ED25519, key.as_bytes())
        .verify(message, signature.as_bytes())
        .is_ok()
}

/// Signs `message` with the key whose seed is `seed`. `None` when the seed
/// is not the private half of `key`: something else was kept under its name.
fn sign(seed: &[u8], key: &PublicKey, message: &[u8]) -> Option<Signature> {
    let pair = Ed25519KeyPair::from_seed_and_public_key(seed, key.as_bytes()).ok()?;
    let signature = pair.sign(message);
    Some(Signature::new(signature.as_ref().try_into().ok()?))
}

/// A new key from the system's generator, kept in `keystore` under its
/// public half.
fn generate(keystore: &Keystore, random: &SystemRandom) -> Result<PublicKey, KeysError> {
    let mut seed = Zeroizing::new([0_u8; 32]);
    random.fill(seed.as_mut()).map_err(|_| KeysError::Random)?;
    let pair = Ed25519KeyPair::from_seed_unchecked(seed.as_ref()).map_err(|_| KeysError::Random)?;
    let key = PublicKey::new(
        pair.public_key()
            .as_ref()
            .try_into()
            .map_err(|_| KeysError::Random)?,
    );
    keystore.add(&key, seed.as_ref())?;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::OsStr;

    use dure_team::id::{DeviceId, OrgId};
    use dure_team::identity::{Credential, HostFingerprint, Opener, Session};
    use serde::Deserialize;

    use super::*;

    /// `crates/dure-app/team/testdata/identity-v1.json`, as far as an
    /// Ed25519 adapter is concerned: keys, and what each signed.
    #[derive(Deserialize)]
    struct Vectors {
        keys: BTreeMap<String, Key>,
        signed: Vec<Case>,
        signatures: Vec<Made>,
    }

    #[derive(Deserialize)]
    struct Key {
        seed: String,
        public: PublicKey,
    }

    #[derive(Deserialize)]
    struct Case {
        case: String,
        fields: serde_json::Value,
        token: Option<String>,
        #[serde(flatten)]
        made: Made,
        relabelled: Relabelled,
    }

    #[derive(Deserialize)]
    struct Made {
        by: String,
        input: String,
        signature: Signature,
    }

    #[derive(Deserialize)]
    struct Relabelled {
        input: String,
        signature: Signature,
    }

    fn vectors() -> Vectors {
        serde_json::from_str(include_str!(
            "../../../crates/dure-app/team/testdata/identity-v1.json"
        ))
        .expect("reads")
    }

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex"))
            .collect()
    }

    /// A disposable root with the file store, as a QA runner starts the app.
    fn file_store() -> (tempfile::TempDir, Keystore) {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("qa/.dure");
        let account = temporary.path().join("account/.dure");
        std::fs::create_dir_all(&root).unwrap();
        let keystore = Keystore::choose(&root, Some(OsStr::new("1")), Some(&account)).unwrap();
        assert_eq!(keystore.class(), Class::File);
        (temporary, keystore)
    }

    #[test]
    fn every_signature_of_the_contract_s_vectors() {
        let vectors = vectors();
        for (name, key) in &vectors.keys {
            let pair = Ed25519KeyPair::from_seed_unchecked(&bytes(&key.seed)).unwrap();
            assert_eq!(pair.public_key().as_ref(), key.public.as_bytes(), "{name}");
        }
        let made = vectors.signed.iter().map(|case| &case.made);
        for Made {
            by,
            input,
            signature,
        } in made.chain(&vectors.signatures)
        {
            let key = &vectors.keys[by];
            let input = bytes(input);
            assert_eq!(
                sign(&bytes(&key.seed), &key.public, &input),
                Some(*signature),
                "{by}"
            );
            assert!(verify(&key.public, &input, signature), "{by}");

            let mut changed = input.clone();
            *changed.last_mut().unwrap() ^= 1;
            assert!(!verify(&key.public, &changed, signature), "{by}");
            for (other, other_key) in &vectors.keys {
                if other_key.public != key.public {
                    assert!(
                        !verify(&other_key.public, &input, signature),
                        "{by} as {other}"
                    );
                }
            }
        }
        for case in &vectors.signed {
            let key = &vectors.keys[&case.made.by].public;
            let relabelled = bytes(&case.relabelled.input);
            assert!(
                verify(key, &relabelled, &case.relabelled.signature),
                "{}",
                case.case
            );
            assert!(
                !verify(key, &relabelled, &case.made.signature),
                "{}",
                case.case
            );
        }
    }

    #[test]
    fn a_seed_under_another_key_s_name_signs_nothing() {
        let vectors = vectors();
        let (theo, mina) = (&vectors.keys["theo"], &vectors.keys["mina"]);
        assert_eq!(sign(&bytes(&theo.seed), &mina.public, b"anything"), None);
        assert_eq!(sign(b"short", &theo.public, b"anything"), None);
    }

    #[test]
    fn a_device_opens_a_session_as_the_contract_spells_it() {
        let vectors = vectors();
        let case = vectors
            .signed
            .iter()
            .find(|case| {
                case.token
                    .as_deref()
                    .is_some_and(|token| token.starts_with("dk1."))
            })
            .expect("a dk1 vector");
        let field = |name: &str| case.fields[name].as_str().expect("a text field");
        let theo = &vectors.keys["theo"];
        let device = &vectors.keys[&case.made.by];

        let (_temporary, keystore) = file_store();
        keystore.add(&theo.public, &bytes(&theo.seed)).unwrap();
        keystore.add(&device.public, &bytes(&device.seed)).unwrap();
        let keys =
            OrganizationKeys::open(&keystore, &Class::File.name(), theo.public, device.public)
                .unwrap();

        let session = Session {
            organization: OrgId::new("org-harbor").unwrap(),
            host: HostFingerprint::new(bytes(field("host")).try_into().unwrap()),
            exported: bytes(field("exported")).try_into().unwrap(),
        };
        let opener = Opener::Device(DeviceId::new(field("device")).unwrap());
        let credential = Credential::sign(opener, &session, &keys, &device.public).unwrap();
        assert_eq!(Some(credential.to_string()), case.token);
        assert!(credential.opens(&session, &device.public, &keys));
    }

    #[test]
    fn new_keys_sign_and_verify_through_the_store_only() {
        let (_temporary, keystore) = file_store();
        let keys = OrganizationKeys::generate(&keystore).unwrap();
        assert_ne!(keys.person(), keys.device());
        assert_eq!(keys.class().as_str(), "file");

        let session = Session {
            organization: OrgId::new("org-harbor").unwrap(),
            host: HostFingerprint::new([7; 32]),
            exported: [9; 32],
        };
        let opener = || Opener::Device(DeviceId::new("mdev-1").unwrap());
        let credential = Credential::sign(opener(), &session, &keys, keys.device()).unwrap();
        assert!(credential.opens(&session, keys.device(), &keys));
        assert!(!credential.opens(&session, keys.person(), &keys));

        // Only these two keys sign, and only while the keystore has them.
        let stranger = PublicKey::new([5; 32]);
        assert_eq!(
            Credential::sign(opener(), &session, &keys, &stranger),
            Err(KeyUnavailable)
        );
        let reopened =
            OrganizationKeys::open(&keystore, &keys.class(), *keys.person(), *keys.device())
                .unwrap();
        keys.forget().unwrap();
        assert_eq!(
            Credential::sign(opener(), &session, &reopened, reopened.device()),
            Err(KeyUnavailable)
        );
        reopened.forget().unwrap();
    }

    #[test]
    fn one_organization_s_keys_never_sign_for_another() {
        // Every organization of one home shares its keystore.
        let (_temporary, keystore) = file_store();
        let harbor = OrganizationKeys::generate(&keystore).unwrap();
        let other = OrganizationKeys::generate(&keystore).unwrap();
        let session = Session {
            organization: OrgId::new("org-harbor").unwrap(),
            host: HostFingerprint::new([7; 32]),
            exported: [9; 32],
        };
        let opener = || Opener::Device(DeviceId::new("mdev-1").unwrap());
        for key in [other.person(), other.device()] {
            assert_eq!(
                Credential::sign(opener(), &session, &harbor, key),
                Err(KeyUnavailable)
            );
        }
        assert!(Credential::sign(opener(), &session, &other, other.device()).is_ok());
    }

    #[test]
    fn a_key_kept_under_another_class_is_never_read() {
        let (_temporary, keystore) = file_store();
        let keys = OrganizationKeys::generate(&keystore).unwrap();
        for class in [Class::OsBound, Class::OsUnbound] {
            let opened =
                OrganizationKeys::open(&keystore, &class.name(), *keys.person(), *keys.device());
            assert_eq!(opened.unwrap_err(), KeysError::OtherClass);
        }
        let unknown = KeystoreClass::new("tpm_bound").unwrap();
        let opened = OrganizationKeys::open(&keystore, &unknown, *keys.person(), *keys.device());
        assert_eq!(opened.unwrap_err(), KeysError::OtherClass);
    }

    #[test]
    fn a_planted_seed_signs_nothing() {
        let (_temporary, keystore) = file_store();
        let keys = OrganizationKeys::generate(&keystore).unwrap();
        let session = Session {
            organization: OrgId::new("org-harbor").unwrap(),
            host: HostFingerprint::new([7; 32]),
            exported: [9; 32],
        };
        // Another program deletes the key and keeps its own seed under the
        // same name, which any program of the same user can do.
        keystore.remove(keys.device()).unwrap();
        keystore.add(keys.device(), &[3; 32]).unwrap();
        let opener = Opener::Device(DeviceId::new("mdev-1").unwrap());
        assert_eq!(
            Credential::sign(opener, &session, &keys, keys.device()),
            Err(KeyUnavailable)
        );
    }
}
