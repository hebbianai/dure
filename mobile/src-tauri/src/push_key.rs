//! This install's push key and the grants it signs (#660).
//!
//! A paired computer may have alerts sent to this phone only while it holds a
//! grant this key signed over the fingerprint the phone pinned for that
//! computer at QR scan. The push service binds the key to this phone's APNs
//! token once the phone proves it receives that token's alerts: the service
//! sends a challenge alert, and the next grant carries its nonce
//! ([`crate::push::PushChallenges`]). The service is the only party that
//! verifies a grant; this module only signs.
//!
//! # Where it lives
//!
//! The key is a credential ([`crate::credential_store`]): on iOS a Keychain
//! item kept to this device, in the app's own access group, so a backup
//! cannot carry it to another phone. A phone writes it nowhere else: a key
//! its store does not keep is an error that says to reset the device. Where
//! the platform has no store (a desktop), it is a private file in the push key
//! folder ([`crate::key_slot`]). A file an older build left there moves into
//! the store at every start ([`move_key`]), so a phone keeps the key the
//! service bound to its alerts.
//!
//! The epoch and the record of what was granted are files in the push key
//! folder ([`root_for`]): in the app's own sandbox, never in the App Group
//! container the notification service extension shares, which has no use for
//! them. Not in the configuration directory either, because
//! `shared_config::adopt` may move that whole directory into the group. On iOS
//! the folder is excluded from backup.
//!
//! A key is used only beside its epoch. One whose epoch file is gone cannot
//! know the epoch the service last saw for it, and guessing low would have
//! every grant refused, so a new key is minted, starting its own count.
//!
//! # What losing it costs
//!
//! One more proof. A device reset forgets the key and deletes the folder, as
//! the reset screen promises for device keys, and a reinstall loses both. The
//! next sync mints a new key, the service challenges it, and the phone signs
//! the challenge back. The key is a per-install pseudonymous identifier: the
//! service sees its public half and nothing that names the person.
//!
//! # Taking a grant back
//!
//! Every grant carries the key's epoch, and the service refuses a grant whose
//! epoch is lower than the newest one it has seen for the key. A grant that
//! must end before it expires is ended by raising the epoch; the next sync
//! carries the new epoch to the service through any computer still paired.
//! The epoch rises when:
//!
//! - a computer leaves the paired store ([`supersede`]): grants it still
//!   holds must stop working, even though it was never told;
//! - the phone asks for fewer alerts than it already granted at this epoch
//!   ([`PushKey::prepare_grants`]): a computer that missed the change must not
//!   keep sending what the wider grant allowed. The widest preference granted
//!   at the current epoch is recorded beside the epoch for this.
//!
//! Turning alerts on, or asking for more of them, keeps the epoch: no grant
//! already given allows more than the new one.

use crate::credential_store::CredentialKind;
use crate::key_slot::{self, write_private_file, KeyKind, KeySlot};
use dure_hub_protocol::push::{
    grant_signing_input, push_key_id, PushGrant, PushGrantClaims, PushGrantClaimsRead, PushId,
    PushNonce, PushPreference, PushSubscription, PUSH_GRANT_LIFETIME_SECS, PUSH_GRANT_VERSION,
};
use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair as _, ECDSA_P256_SHA256_ASN1_SIGNING};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The folder's name when the platform gives the app a local data folder of
/// its own.
const PUSH_DIRECTORY: &str = "push";

/// The PKCS#8 document of the P-256 key: the credential's name, and the
/// file that holds it where there is no store.
const KEY_FILE: &str = "push-key.p8";

/// The push key, as its slot names it in errors.
static PUSH_KEY: KeyKind = KeyKind {
    credential: CredentialKind::PushKey,
    read: "read this phone's alert key",
    keep: "keep this phone's alert key",
    delete: "delete this phone's alert key",
};

fn slot(key_file: &Path) -> KeySlot<'_> {
    KeySlot::new(&PUSH_KEY, key_file)
}

/// The epoch every grant carries, in decimal. The service refuses a grant
/// older than the last one it saw, so this number never goes down.
const EPOCH_FILE: &str = "epoch";

const FIRST_EPOCH: u64 = 1;

/// The widest preference this key granted at an epoch ([`Granted`]). It is
/// written before a grant for any other preference is signed.
const GRANTED_FILE: &str = "granted.json";

/// What [`GRANTED_FILE`] holds. A record for an older epoch than the current
/// one means nothing was granted since the epoch rose.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Granted {
    epoch: u64,
    preference: PushPreference,
}

/// Where the push key lives, given the folder the platform gives the app for
/// its configuration (`own_config`, which `shared_config::adopt` may move into
/// the App Group) and for its local data (`local_data`). None when the
/// configuration folder has no name to put a sibling beside.
pub fn root_for(own_config: &Path, local_data: &Path) -> Option<PathBuf> {
    if !local_data.starts_with(own_config) {
        return Some(local_data.join(PUSH_DIRECTORY));
    }
    // One folder for both (iOS): a sibling, which the move leaves in place.
    let mut name = own_config.file_name()?.to_os_string();
    name.push(".push");
    Some(own_config.with_file_name(name))
}

/// The key, the epoch its grants carry, and the widest preference it
/// granted at that epoch.
pub struct PushKey {
    pair: EcdsaKeyPair,
    epoch: u64,
    /// None: no grant at this epoch yet.
    granted: Option<PushPreference>,
}

/// The private half never prints; the key id names the key.
impl std::fmt::Debug for PushKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PushKey")
            .field("key", &self.key_id().as_str())
            .field("epoch", &self.epoch)
            .field("granted", &self.granted)
            .finish()
    }
}

impl PushKey {
    /// The key for `root`, minted on first use. A stored key that no longer
    /// parses is replaced: an unusable key has nothing left to protect, and
    /// a new one only has to prove receipt again. So is one whose epoch is
    /// gone (see the module's docs).
    pub fn load_or_create(root: &Path) -> Result<Self, String> {
        let rng = SystemRandom::new();
        let key_file = root.join(KEY_FILE);
        let slot = slot(&key_file);
        let epoch = read_epoch(root)?;
        let stored = match epoch {
            Some(_) => slot
                .read()
                .map_err(|error| error.to_string())?
                .and_then(|bytes| {
                    EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &bytes, &rng).ok()
                }),
            None => None,
        };
        let minted = stored.is_none();
        let pair = match stored {
            Some(pair) => pair,
            None => {
                prepare(root)?;
                let minted = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
                    .map_err(|_| "Could not create this phone's alert key".to_string())?;
                slot.write(minted.as_ref())
                    .map_err(|error| error.to_string())?;
                EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, minted.as_ref(), &rng)
                    .map_err(|_| "Could not read this phone's new alert key".to_string())?
            }
        };
        let epoch = match epoch {
            Some(epoch) => epoch,
            None => create_epoch(root)?,
        };
        Ok(Self {
            pair,
            epoch,
            // A key minted just now has signed nothing.
            granted: if minted {
                None
            } else {
                load_granted(root, epoch)
            },
        })
    }

    /// The name the service and challenges give this key.
    pub fn key_id(&self) -> PushId {
        push_key_id(self.pair.public_key().as_ref())
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Readies this key to sign grants for `preference`, before any is
    /// signed. Asking for fewer alerts than this epoch already granted
    /// raises the epoch first, so the service refuses the wider grants.
    /// Afterwards the record names exactly `preference`. Called under the
    /// device reset guard, in the same hold as [`Self::load_or_create`].
    pub fn prepare_grants(
        &mut self,
        root: &Path,
        preference: PushPreference,
    ) -> Result<(), String> {
        if self
            .granted
            .is_some_and(|granted| wider(granted, preference))
        {
            self.epoch = raise_epoch(root, self.epoch)?;
            self.granted = None;
        }
        if self.granted == Some(preference) {
            return Ok(());
        }
        let record = Granted {
            epoch: self.epoch,
            preference,
        };
        let bytes = serde_json::to_vec(&record).map_err(|error| error.to_string())?;
        write_private_file(&root.join(GRANTED_FILE), &bytes).map_err(|error| error.to_string())?;
        self.granted = Some(preference);
        Ok(())
    }

    /// A grant that lets the computer pinned as `hub` have alerts sent for
    /// `subscription` until [`PUSH_GRANT_LIFETIME_SECS`] after `now` (Unix
    /// seconds). `nonce` answers the service's challenge for this key.
    pub fn mint_grant(
        &self,
        hub: &str,
        subscription: &PushSubscription,
        nonce: Option<PushNonce>,
        now: u64,
    ) -> Result<PushGrant, String> {
        // Only what [`Self::prepare_grants`] recorded is signed, so a later
        // narrower preference always knows to raise the epoch.
        if self.granted != Some(subscription.preference) {
            return Err("This phone's alert key was not readied for this alert preference".into());
        }
        let claims = PushGrantClaims {
            version: PUSH_GRANT_VERSION,
            token: subscription.token.clone(),
            environment: subscription.environment,
            hub: hub.to_string(),
            preference: subscription.preference,
            epoch: self.epoch,
            issued_at: now,
            expires_at: now.saturating_add(PUSH_GRANT_LIFETIME_SECS),
            nonce,
        }
        .to_canonical_bytes();
        // Claims this build cannot read back are claims the service refuses
        // too: a pinned value that is not a fingerprint stops here, unsigned.
        if !matches!(
            PushGrantClaims::parse(&claims),
            Ok(PushGrantClaimsRead::Known(_))
        ) {
            return Err("This computer's pinned fingerprint cannot be named in an alert grant. Pair it again.".into());
        }
        let signature = self
            .pair
            .sign(&SystemRandom::new(), &grant_signing_input(&claims))
            .map_err(|_| "Could not sign the alert grant".to_string())?;
        PushGrant::new(
            self.pair.public_key().as_ref().to_vec(),
            claims,
            signature.as_ref().to_vec(),
        )
        .map_err(str::to_string)
    }
}

/// Ends every grant this install's key signed before now: the epoch rises,
/// and the service refuses grants below it once the next sync carries it.
/// `false` when no epoch was ever written, so no grant was ever signed.
/// Called under the device reset guard.
pub fn supersede(root: &Path) -> Result<bool, String> {
    match read_epoch(root)? {
        Some(epoch) => {
            raise_epoch(root, epoch)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

/// At start, move the key an older build wrote in `root` into this
/// platform's credential store, where there is one: its file goes once the
/// store gives the key back the same. Until then the file holds it, and a
/// sync signs with it as before.
///
/// A copy a write staged and never put in place goes in any case: nothing
/// ever loaded it, so it signed nothing.
pub fn move_key(root: &Path) -> Result<(), String> {
    let key_file = root.join(KEY_FILE);
    let moved = slot(&key_file).move_in().map_err(|error| error.to_string());
    let staged = key_slot::remove_staged(&key_file)
        .map_err(|error| format!("Could not delete this phone's staged alert key: {error}"));
    moved.and(staged)
}

/// Whether a grant for `granted` allows alerts one for `wanted` does not.
fn wider(granted: PushPreference, wanted: PushPreference) -> bool {
    granted == PushPreference::All && wanted != PushPreference::All
}

fn raise_epoch(root: &Path, from: u64) -> Result<u64, String> {
    let next = from
        .checked_add(1)
        .ok_or("This phone's alert epoch cannot rise any further")?;
    write_private_file(&root.join(EPOCH_FILE), next.to_string().as_bytes())
        .map_err(|error| error.to_string())?;
    Ok(next)
}

/// The widest preference granted at `epoch`. A record that cannot be read,
/// or none at all from a key that signed before records were kept, could
/// have allowed every alert.
fn load_granted(root: &Path, epoch: u64) -> Option<PushPreference> {
    let record = fs::read(root.join(GRANTED_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Granted>(&bytes).ok());
    match record {
        Some(record) if record.epoch < epoch => None,
        Some(record) if record.epoch == epoch => Some(record.preference),
        _ => Some(PushPreference::All),
    }
}

/// The folder, made and excluded from backup before anything is written in
/// it: a backup restored to another phone must not carry this phone's key,
/// where the folder holds it, or its epoch there.
fn prepare(root: &Path) -> Result<(), String> {
    crate::device_backup::exclude_from_backup(root)
}

/// The epoch every grant carries, or `None` when none was ever written.
fn read_epoch(root: &Path) -> Result<Option<u64>, String> {
    match fs::read_to_string(root.join(EPOCH_FILE)) {
        // Never reset to the first epoch: a lower epoch than the service saw
        // is refused, so guessing low would stop every alert.
        Ok(text) => parse_epoch(&text).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("Could not read this phone's alert epoch: {error}")),
    }
}

fn create_epoch(root: &Path) -> Result<u64, String> {
    prepare(root)?;
    write_private_file(&root.join(EPOCH_FILE), FIRST_EPOCH.to_string().as_bytes())
        .map_err(|error| error.to_string())?;
    Ok(FIRST_EPOCH)
}

fn parse_epoch(text: &str) -> Result<u64, String> {
    text.trim()
        .parse()
        .map_err(|_| "This phone's alert epoch is unreadable".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use dure_hub_protocol::push::{ApnsEnvironment, PushLanguage, PUSH_GRANT_MAX_LIFETIME_SECS};
    use ring::signature::{UnparsedPublicKey, ECDSA_P256_SHA256_ASN1};

    /// What the service does with a grant's signature, with the same
    /// algorithm: ASN.1 DER ECDSA P-256 SHA-256 over the signing input.
    fn signature_holds(key: &[u8], claims: &[u8], signature: &[u8]) -> bool {
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, key)
            .verify(&grant_signing_input(claims), signature)
            .is_ok()
    }

    fn subscription(preference: PushPreference) -> PushSubscription {
        PushSubscription {
            token: "a1b2c3d4".to_string().try_into().unwrap(),
            environment: ApnsEnvironment::Production,
            preference,
            language: PushLanguage::En,
        }
    }

    /// The vectors S0 wrote with node: ring reaches the same signature
    /// verdict on each, so a grant this phone signs is one the service's
    /// verifier accepts, and a tampered one is not.
    #[test]
    fn ring_reaches_every_vectors_signature_verdict() {
        let vectors: serde_json::Value = serde_json::from_str(include_str!(
            "../../../crates/dure-hub-protocol/testdata/push-grant-v1.json"
        ))
        .unwrap();
        let vectors = vectors["vectors"].as_array().unwrap();
        assert!(vectors.len() >= 14, "{}", vectors.len());
        for vector in vectors {
            let field = |name: &str| {
                URL_SAFE_NO_PAD
                    .decode(vector[name].as_str().unwrap())
                    .unwrap()
            };
            assert_eq!(
                signature_holds(&field("key"), &field("claims"), &field("signature")),
                vector["signatureValid"].as_bool().unwrap(),
                "{}",
                vector["name"]
            );
            assert_eq!(
                push_key_id(&field("key")).as_str(),
                vector["keyId"].as_str().unwrap(),
                "{}",
                vector["name"]
            );
        }
    }

    #[test]
    fn a_minted_grant_names_this_computer_and_subscription_and_verifies() {
        let root = tempfile::tempdir().unwrap();
        let mut key = PushKey::load_or_create(root.path()).unwrap();
        key.prepare_grants(root.path(), PushPreference::Approvals)
            .unwrap();
        let hub = dure_hub_protocol::fingerprint::of_der(b"laptop");
        let now = 1_795_686_400;
        let nonce: PushNonce = "0123456789abcdef0123456789abcdef"
            .to_string()
            .try_into()
            .unwrap();
        let wanted = subscription(PushPreference::Approvals);

        let grant = key
            .mint_grant(&hub, &wanted, Some(nonce.clone()), now)
            .unwrap();

        let Ok(PushGrantClaimsRead::Known(claims)) = grant.read_claims() else {
            panic!("a minted grant reads as known claims");
        };
        assert_eq!(
            claims,
            PushGrantClaims {
                version: PUSH_GRANT_VERSION,
                token: wanted.token.clone(),
                environment: ApnsEnvironment::Production,
                hub,
                preference: PushPreference::Approvals,
                epoch: FIRST_EPOCH,
                issued_at: now,
                expires_at: now + PUSH_GRANT_LIFETIME_SECS,
                nonce: Some(nonce),
            }
        );
        assert!(claims.expires_at - claims.issued_at <= PUSH_GRANT_MAX_LIFETIME_SECS);
        assert_eq!(grant.key_id(), key.key_id());
        assert!(signature_holds(
            grant.key(),
            grant.claims(),
            grant.signature()
        ));
        // The grant crosses the desktop as JSON and stays the same grant.
        let wire = serde_json::to_string(&grant).unwrap();
        assert_eq!(serde_json::from_str::<PushGrant>(&wire).unwrap(), grant);
    }

    #[test]
    fn a_pinned_value_that_is_not_a_fingerprint_is_never_signed() {
        let root = tempfile::tempdir().unwrap();
        let mut key = PushKey::load_or_create(root.path()).unwrap();
        key.prepare_grants(root.path(), PushPreference::All)
            .unwrap();
        assert!(key
            .mint_grant(
                "SHA256:short",
                &subscription(PushPreference::All),
                None,
                1_795_686_400
            )
            .is_err());
    }

    /// What a sync does with the key under the reset guard: load it, then
    /// ready it for the preference it is about to grant.
    fn ready(root: &Path, preference: PushPreference) -> PushKey {
        let mut key = PushKey::load_or_create(root).unwrap();
        key.prepare_grants(root, preference).unwrap();
        key
    }

    /// Each sync loads the key afresh, so every step reads the files back.
    #[test]
    fn the_epoch_rises_only_when_fewer_alerts_are_asked_for_than_were_granted() {
        let root = tempfile::tempdir().unwrap();
        let steps = [
            // Alerts turned on with approvals only: the first grant.
            (PushPreference::Approvals, FIRST_EPOCH),
            // More alerts: no grant already given allows more.
            (PushPreference::All, FIRST_EPOCH),
            (PushPreference::All, FIRST_EPOCH),
            // Fewer: the grants for every alert must stop working.
            (PushPreference::Approvals, FIRST_EPOCH + 1),
            (PushPreference::Approvals, FIRST_EPOCH + 1),
            (PushPreference::All, FIRST_EPOCH + 1),
            // Off in between loads no key and grants nothing, so turning
            // alerts back on with fewer of them still ends the wider grants.
            (PushPreference::Approvals, FIRST_EPOCH + 2),
        ];
        for (index, (preference, epoch)) in steps.into_iter().enumerate() {
            let key = ready(root.path(), preference);
            assert_eq!(key.epoch(), epoch, "step {index}: {preference:?}");
            let grant = key
                .mint_grant(
                    &dure_hub_protocol::fingerprint::of_der(b"laptop"),
                    &subscription(preference),
                    None,
                    1_795_686_400,
                )
                .unwrap();
            let Ok(PushGrantClaimsRead::Known(claims)) = grant.read_claims() else {
                panic!("a minted grant reads as known claims");
            };
            assert_eq!((claims.epoch, claims.preference), (epoch, preference));
        }
    }

    /// Only what was readied is signed: a grant the record does not name
    /// could not be taken back when the preference narrows later.
    #[test]
    fn a_grant_is_signed_only_for_the_preference_the_key_was_readied_for() {
        let root = tempfile::tempdir().unwrap();
        let hub = dure_hub_protocol::fingerprint::of_der(b"laptop");
        let now = 1_795_686_400;
        let mut key = PushKey::load_or_create(root.path()).unwrap();
        assert!(key
            .mint_grant(&hub, &subscription(PushPreference::Approvals), None, now)
            .is_err());
        key.prepare_grants(root.path(), PushPreference::All)
            .unwrap();
        assert!(key
            .mint_grant(&hub, &subscription(PushPreference::Approvals), None, now)
            .is_err());
        assert!(key
            .mint_grant(&hub, &subscription(PushPreference::All), None, now)
            .is_ok());
    }

    /// A computer left the paired store: the epoch rises, and the next sync
    /// grants the computers still paired at the new one.
    #[test]
    fn superseding_raises_the_epoch_and_starts_it_with_nothing_granted() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("push");
        // No epoch yet: nothing was ever granted, and nothing is written.
        assert_eq!(supersede(&folder), Ok(false));
        assert!(!folder.exists());

        ready(&folder, PushPreference::All);
        assert_eq!(supersede(&folder), Ok(true));
        let mut key = PushKey::load_or_create(&folder).unwrap();
        assert_eq!(key.epoch(), FIRST_EPOCH + 1);
        assert!(key
            .mint_grant(
                &dure_hub_protocol::fingerprint::of_der(b"laptop"),
                &subscription(PushPreference::All),
                None,
                1_795_686_400,
            )
            .is_err());
        // Nothing was granted at the new epoch, so fewer alerts need no
        // second rise.
        key.prepare_grants(&folder, PushPreference::Approvals)
            .unwrap();
        assert_eq!(key.epoch(), FIRST_EPOCH + 1);

        fs::write(folder.join(EPOCH_FILE), b"seven").unwrap();
        assert!(supersede(&folder).is_err());
    }

    /// A key that signed before the record existed, or whose record cannot
    /// be read, may have granted every alert.
    #[test]
    fn a_key_without_a_readable_record_counts_as_having_granted_every_alert() {
        let root = tempfile::tempdir().unwrap();
        let first = PushKey::load_or_create(root.path()).unwrap();
        assert_eq!(first.granted, None, "a key minted now has signed nothing");

        let older = PushKey::load_or_create(root.path()).unwrap();
        assert_eq!(older.granted, Some(PushPreference::All));
        assert_eq!(
            ready(root.path(), PushPreference::Approvals).epoch(),
            FIRST_EPOCH + 1
        );

        fs::write(root.path().join(GRANTED_FILE), b"{").unwrap();
        assert_eq!(
            ready(root.path(), PushPreference::Approvals).epoch(),
            FIRST_EPOCH + 2
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_key_is_minted_once_kept_private_and_reused() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("dev.hebbian.ide.mobile.push");

        let first = PushKey::load_or_create(&folder).unwrap();
        let again = PushKey::load_or_create(&folder).unwrap();

        assert_eq!(first.key_id(), again.key_id());
        assert_eq!((first.epoch(), again.epoch()), (FIRST_EPOCH, FIRST_EPOCH));
        let mode = fs::metadata(folder.join(KEY_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
        let mut files: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        assert_eq!(files, [EPOCH_FILE, KEY_FILE]);
        // The record of what was granted is private too.
        ready(&folder, PushPreference::Approvals);
        for file in [EPOCH_FILE, GRANTED_FILE] {
            let mode = fs::metadata(folder.join(file))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{file}: {mode:o}");
        }
        // The private half never prints.
        let printed = format!("{first:?}");
        assert!(printed.contains(first.key_id().as_str()), "{printed}");
    }

    #[test]
    fn an_unusable_key_is_replaced_and_an_unreadable_epoch_is_not_guessed() {
        let root = tempfile::tempdir().unwrap();
        let first = PushKey::load_or_create(root.path()).unwrap();
        fs::write(root.path().join(KEY_FILE), b"truncated").unwrap();
        let replaced = PushKey::load_or_create(root.path()).unwrap();
        assert_ne!(first.key_id(), replaced.key_id());

        fs::write(root.path().join(EPOCH_FILE), b"seven").unwrap();
        assert!(PushKey::load_or_create(root.path()).is_err());
        fs::write(root.path().join(EPOCH_FILE), b"7\n").unwrap();
        assert_eq!(PushKey::load_or_create(root.path()).unwrap().epoch(), 7);
    }

    mod with_a_credential_store {
        use super::*;
        use crate::credential_store::memory::MemoryStore;
        use crate::credential_store::{testing, RESET_ADVICE};

        fn store() -> &'static MemoryStore {
            Box::leak(Box::default())
        }

        fn files(folder: &Path) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(folder)
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            names
        }

        /// #2183: a phone's store is the only place the push key goes. A key
        /// it does not keep is its error, which says to reset the device,
        /// and nothing holds the key: no file, and no copy in the store.
        #[test]
        fn keeps_no_key_anywhere_when_the_store_does_not_keep_it() {
            for fault in ["refused", "corrupted", "unavailable"] {
                let root = tempfile::tempdir().unwrap();
                let folder = root.path().join("push");
                let credentials = store();
                match fault {
                    "refused" => *credentials.refuse_writes.lock().unwrap() = true,
                    "corrupted" => *credentials.corrupt_writes.lock().unwrap() = true,
                    _ => *credentials.unavailable.lock().unwrap() = true,
                }
                let _platform = testing::use_store(credentials);

                let refusal = PushKey::load_or_create(&folder).unwrap_err();

                assert!(refusal.ends_with(RESET_ADVICE), "{fault}: {refusal}");
                assert!(credentials.items.lock().unwrap().is_empty(), "{fault}");
                assert_eq!(files(&folder), Vec::<String>::new(), "{fault}");
            }
        }

        /// The bytes the store keeps as the push key.
        fn kept(credentials: &MemoryStore) -> Option<Vec<u8>> {
            credentials
                .items
                .lock()
                .unwrap()
                .get(&(CredentialKind::PushKey, KEY_FILE.to_string()))
                .cloned()
        }

        #[test]
        fn keeps_the_key_in_the_store_and_none_on_disk() {
            let root = tempfile::tempdir().unwrap();
            let folder = root.path().join("push");
            let credentials = store();
            let _platform = testing::use_store(credentials);

            let first = ready(&folder, PushPreference::Approvals);
            let again = PushKey::load_or_create(&folder).unwrap();

            assert_eq!(first.key_id(), again.key_id());
            assert_eq!(again.granted, Some(PushPreference::Approvals));
            assert!(kept(credentials).is_some());
            assert_eq!(files(&folder), [EPOCH_FILE, GRANTED_FILE]);
        }

        /// #2183: a phone updated from a build that kept the key in a file
        /// signs with the same key, so the service's binding of it to this
        /// phone's alerts holds. The file goes once the store keeps the key.
        #[test]
        fn an_older_builds_key_file_carries_over_into_the_store() {
            let root = tempfile::tempdir().unwrap();
            let folder = root.path().join("push");
            // The older build: no store, a key file, an epoch and a record.
            let older = ready(&folder, PushPreference::All);
            assert_eq!(supersede(&folder), Ok(true));
            let older = (older.key_id(), FIRST_EPOCH + 1);
            let key_file = fs::read(folder.join(KEY_FILE)).unwrap();
            // A copy staged by a write that never finished goes too.
            fs::write(folder.join(format!("{KEY_FILE}.new")), b"staged").unwrap();

            // A store that does not keep it, or gives back other bytes: the
            // file stays and still signs, and the store keeps nothing.
            for fault in ["refused", "corrupted"] {
                let failing = store();
                match fault {
                    "refused" => *failing.refuse_writes.lock().unwrap() = true,
                    _ => *failing.corrupt_writes.lock().unwrap() = true,
                }
                let _platform = testing::use_store(failing);
                assert_eq!(move_key(&folder), Ok(()), "{fault}");
                let key = PushKey::load_or_create(&folder).unwrap();
                assert_eq!((key.key_id(), key.epoch()), older, "{fault}");
                assert_eq!(kept(failing), None, "{fault}");
                assert_eq!(
                    fs::read(folder.join(KEY_FILE)).unwrap(),
                    key_file,
                    "{fault}"
                );
            }

            let credentials = store();
            let _platform = testing::use_store(credentials);
            assert_eq!(move_key(&folder), Ok(()));
            assert_eq!(kept(credentials), Some(key_file));
            assert_eq!(files(&folder), [EPOCH_FILE, GRANTED_FILE]);
            let key = PushKey::load_or_create(&folder).unwrap();
            assert_eq!((key.key_id(), key.epoch()), older);
            // Moved again at the next start: nothing left to move.
            assert_eq!(move_key(&folder), Ok(()));
            assert!(kept(credentials).is_some());
        }

        /// An older build stopped between staging a new key and putting it
        /// in place: the staged copy was never loaded, so it signed nothing
        /// and goes at the next start, store or no store.
        #[test]
        fn a_staged_key_that_never_took_its_place_goes_at_start() {
            for with_store in [true, false] {
                let root = tempfile::tempdir().unwrap();
                let folder = root.path().join("push");
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join(EPOCH_FILE), b"3").unwrap();
                fs::write(folder.join(format!("{KEY_FILE}.new")), b"staged").unwrap();
                let credentials = store();
                let _platform = with_store.then(|| testing::use_store(credentials));

                assert_eq!(move_key(&folder), Ok(()), "{with_store}");

                assert_eq!(files(&folder), [EPOCH_FILE], "{with_store}");
                assert_eq!(kept(credentials), None, "{with_store}");
            }
        }

        /// A store that cannot give the key back (the phone not unlocked
        /// since it started) is not one without a key: nothing is minted
        /// over it, and the service's binding holds.
        #[test]
        fn a_refused_read_is_never_taken_for_no_key() {
            let root = tempfile::tempdir().unwrap();
            let folder = root.path().join("push");
            let credentials = store();
            let _platform = testing::use_store(credentials);
            ready(&folder, PushPreference::All);
            let key = kept(credentials);
            let writes = *credentials.writes.lock().unwrap();

            for fault in ["locked", "refused"] {
                match fault {
                    "locked" => *credentials.locked.lock().unwrap() = true,
                    _ => *credentials.refuse_reads.lock().unwrap() = true,
                }
                assert!(PushKey::load_or_create(&folder).is_err(), "{fault}");
                *credentials.locked.lock().unwrap() = false;
                *credentials.refuse_reads.lock().unwrap() = false;
            }
            assert_eq!(*credentials.writes.lock().unwrap(), writes);
            assert_eq!(kept(credentials), key);
        }

        /// A reset that took the folder but left the key, or anything else
        /// that loses the epoch: the key cannot know the epoch the service
        /// last saw, so a new key replaces it and starts its own count.
        #[test]
        fn a_key_whose_epoch_is_gone_is_replaced() {
            let root = tempfile::tempdir().unwrap();
            let folder = root.path().join("push");
            let credentials = store();
            let _platform = testing::use_store(credentials);
            let first = ready(&folder, PushPreference::All);
            assert_eq!(supersede(&folder), Ok(true));
            fs::remove_dir_all(&folder).unwrap();

            let replaced = PushKey::load_or_create(&folder).unwrap();

            assert_ne!(replaced.key_id(), first.key_id());
            assert_eq!(replaced.epoch(), FIRST_EPOCH);
            assert_eq!(replaced.granted, None);
            let again = PushKey::load_or_create(&folder).unwrap();
            assert_eq!(again.key_id(), replaced.key_id());
        }
    }

    /// On iOS the configuration and local data folders are the same, and
    /// `shared_config::adopt` may move that folder into the App Group: the
    /// key goes beside it. Where the platform gives local data a folder of its
    /// own, the key goes there.
    #[test]
    fn the_key_folder_is_never_inside_the_folder_that_moves_into_the_group() {
        let own = Path::new("/sandbox/Library/Application Support/dev.hebbian.ide.mobile");
        assert_eq!(
            root_for(own, own).unwrap(),
            Path::new("/sandbox/Library/Application Support/dev.hebbian.ide.mobile.push")
        );
        assert_eq!(
            root_for(own, &own.join("data")).unwrap(),
            Path::new("/sandbox/Library/Application Support/dev.hebbian.ide.mobile.push")
        );
        let local = Path::new("/home/me/.local/share/dev.hebbian.ide.mobile");
        let config = Path::new("/home/me/.config/dev.hebbian.ide.mobile");
        assert_eq!(root_for(config, local).unwrap(), local.join(PUSH_DIRECTORY));
        assert_eq!(root_for(Path::new("/"), Path::new("/")), None);
    }
}
