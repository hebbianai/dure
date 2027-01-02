//! The two keys this device holds for one team organization, as Ed25519 with
//! `ring`, and the `IdentityKeys` port `dure-team` signs and verifies
//! through.
//!
//! A person key signs certificates and statements, a device key signs
//! credentials, attestations and messages (contract D0, section 2). Which
//! one signs what is decided by the input `dure-team` builds; this module
//! only keeps both and signs with the one it is asked for.

use std::fmt;
use std::path::Path;

use dure_team::id::KeystoreClass;
use dure_team::identity::{IdentityKeys, KeyUnavailable, PublicKey, Signature, SigningInput};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use zeroize::Zeroizing;

use super::keystore::{Class, Item, Keystore, KeystoreError};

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
        let person = generate(keystore, &random, |key| Item::Key(key))?;
        let device = generate(keystore, &random, |key| Item::Key(key)).inspect_err(|_| {
            // Unused, and nothing names it yet.
            let _ = keystore.remove(Item::Key(&person));
        })?;
        Ok(Self {
            keystore: keystore.clone(),
            person,
            device,
        })
    }

    /// The keys kept under `class` in `keystore`, as a record names them.
    /// Nothing is read until something is signed. Only a record whose seal
    /// held opens them (`record.rs`), so nothing signs for trusted state
    /// that failed its check.
    pub(super) fn open(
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
        let person = self.keystore.remove(Item::Key(&self.person));
        self.keystore.remove(Item::Key(&self.device)).and(person)
    }
}

/// A key of this app's own, for what its main window says on a computer where no
/// app runs. No organization knows it, and it signs nothing of theirs.
pub(crate) struct AppKey {
    keystore: Keystore,
    key: PublicKey,
}

impl AppKey {
    /// The key `known` names for the class this build keeps keys under, or a new
    /// one where there is none any more. A store that can't be
    /// read now fails: a new key would be one nobody goes by.
    pub(crate) fn open_or_make(
        app_root: &Path,
        known: impl FnOnce(&str) -> Option<String>,
    ) -> Result<Self, KeysError> {
        let keystore = Keystore::of_the_app(app_root)?;
        let known = known(keystore.class().name().as_str());
        if let Some(key) = known.and_then(|known| PublicKey::parse(&known).ok()) {
            match keystore.read(Item::AppKey(&key)) {
                Ok(_) => return Ok(Self { keystore, key }),
                Err(KeystoreError::Missing) => {}
                Err(error) => return Err(error.into()),
            }
        }
        let key = generate(&keystore, &SystemRandom::new(), |key| Item::AppKey(key))?;
        Ok(Self { keystore, key })
    }

    /// The class it is kept under, as `open_or_make` asks for it.
    pub(crate) fn kept_as(&self) -> String {
        self.keystore.class().name().as_str().to_owned()
    }

    pub(crate) fn public(&self) -> String {
        self.key.to_string()
    }

    pub(crate) fn sign(&self, message: &[u8]) -> Result<String, KeysError> {
        let seed = self.keystore.read(Item::AppKey(&self.key))?;
        sign(&seed, &self.key, message)
            .map(|signature| signature.to_string())
            .ok_or(KeysError::Keystore(KeystoreError::Unavailable))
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
        let seed = self
            .keystore
            .read(Item::Key(key))
            .map_err(|_| KeyUnavailable)?;
        sign(&seed, key, input.as_bytes()).ok_or(KeyUnavailable)
    }
}

/// Whether `signature` is Ed25519's over `message` by the holder of `key`.
/// A `PublicKey` is never one of small order or spelled other than the one
/// canonical way, under which plain Ed25519 takes signatures anybody can
/// make.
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
fn generate(
    keystore: &Keystore,
    random: &SystemRandom,
    item: fn(&PublicKey) -> Item<'_>,
) -> Result<PublicKey, KeysError> {
    let mut seed = Zeroizing::new([0_u8; 32]);
    random.fill(seed.as_mut()).map_err(|_| KeysError::Random)?;
    let pair = Ed25519KeyPair::from_seed_unchecked(seed.as_ref()).map_err(|_| KeysError::Random)?;
    let key = public_half(&pair).ok_or(KeysError::Random)?;
    keystore.add(item(&key), seed.as_ref())?;
    Ok(key)
}

/// The public half of `pair`, through the one check of a key (contract D0,
/// 1.1), as every key the app holds.
fn public_half(pair: &Ed25519KeyPair) -> Option<PublicKey> {
    PublicKey::from_bytes(pair.public_key().as_ref().try_into().ok()?).ok()
}

/// A key of its own for each byte, for the tests of every module.
#[cfg(test)]
pub(crate) fn test_key(byte: u8) -> PublicKey {
    let pair = Ed25519KeyPair::from_seed_unchecked(&[byte; 32]).expect("a seed");
    public_half(&pair).expect("a key")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use dure_team::id::{DeviceId, OrgId};
    use dure_team::identity::{Credential, HostFingerprint, Malformed, Opener, Session};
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

    use super::super::keystore::test_file_store as file_store;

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
    fn a_key_under_which_anyone_can_sign_is_never_a_key() {
        #[derive(Deserialize)]
        struct Weak {
            refused: Vec<String>,
            forged: Forged,
        }
        #[derive(Deserialize)]
        struct Forged {
            key: String,
            signature: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct File {
            weak_keys: Weak,
        }
        let File { weak_keys } = serde_json::from_str(include_str!(
            "../../../crates/dure-app/team/testdata/identity-v1.json"
        ))
        .expect("reads");
        // Plain Ed25519 takes the forged signature for any message...
        let forged = &weak_keys.forged;
        for message in [&b"anything"[..], b"else"] {
            assert!(UnparsedPublicKey::new(&ED25519, bytes(&forged.key))
                .verify(message, &bytes(&forged.signature))
                .is_ok());
        }
        // ...so none of these keys can be one this adapter is asked about.
        assert!(weak_keys.refused.contains(&forged.key));
        for text in &weak_keys.refused {
            assert_eq!(PublicKey::parse(text), Err(Malformed::WeakKey), "{text}");
            let array: [u8; 32] = bytes(text).try_into().unwrap();
            assert_eq!(
                PublicKey::from_bytes(array),
                Err(Malformed::WeakKey),
                "{text}"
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
        keystore
            .add(Item::Key(&theo.public), &bytes(&theo.seed))
            .unwrap();
        keystore
            .add(Item::Key(&device.public), &bytes(&device.seed))
            .unwrap();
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
        let stranger = test_key(5);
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
        keystore.remove(Item::Key(keys.device())).unwrap();
        keystore.add(Item::Key(keys.device()), &[3; 32]).unwrap();
        let opener = Opener::Device(DeviceId::new("mdev-1").unwrap());
        assert_eq!(
            Credential::sign(opener, &session, &keys, keys.device()),
            Err(KeyUnavailable)
        );
    }
}
