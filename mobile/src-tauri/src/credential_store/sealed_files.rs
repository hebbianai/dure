//! Credentials as files, each sealed with AES-256-GCM under a key the files
//! never hold ([`Sealer`]). On Android that key is made in, and never
//! leaves, this device's Keystore ([`super::android`]).
//!
//! Each credential is one file, `<kind>/<hex of its name>.sealed` under the
//! store's folder: a name is hex, so no name leaves its kind's folder. A file
//! is a layout byte, the nonce, then the ciphertext and its tag. The layout,
//! the kind and the name are bound into the seal, so a file copied or moved
//! to another name or kind does not open.
//!
//! The key is made only while no sealed file exists. Once one does, a key
//! the sealer cannot find is an error, never a reason to make another: a new
//! key would leave every file unopenable, and a keystore that only failed to
//! answer would lose them all. For the same reason a sealer that fails beside
//! sealed files is refused, never "not available", which would leave the
//! run to plain files beside them ([`super::platform`]), and a credential it
//! cannot keep then is an error for the caller, never a plain file
//! ([`CredentialStore::may_keep_in_files`]). Listing and removing
//! need no key, so a sweep, an unpairing or a clear still removes the files
//! of a lost key, and once none is left the next write makes a new one.

use super::{CredentialError, CredentialKind, CredentialStore};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const SEALED_SUFFIX: &str = ".sealed";
/// What a write is staged under before it takes the file's name
/// ([`crate::identity_store::write_private_file`]).
const STAGING_SUFFIX: &str = ".new";
/// The first byte of every file: this layout.
const LAYOUT: u8 = 1;
pub const NONCE_BYTES: usize = 12;
pub const TAG_BYTES: usize = 16;
/// A refusal with no error number of its own.
const UNNUMBERED: i32 = -1;

/// Encrypts and decrypts what [`SealedFiles`] keeps, with AES-256-GCM under
/// a key of its own.
pub trait Sealer: Send + Sync {
    /// Whether the key is there, made first when `make` and it is not. A key
    /// that is not there and not to be made is
    /// [`CredentialError::KeyMissing`]; a key this device cannot reach or
    /// make is [`CredentialError::Unavailable`].
    fn ready(&self, make: bool) -> Result<(), CredentialError>;
    /// `plain` encrypted under the key and bound to `bound`: the nonce it
    /// chose, and the ciphertext with its tag. It never makes the key.
    fn encrypt(&self, bound: &[u8], plain: &[u8]) -> Result<(Vec<u8>, Vec<u8>), CredentialError>;
    /// What `sealed` holds, if it was sealed under the key with this nonce
    /// and bound to `bound`; [`CredentialError::NotReadBack`] if not. It
    /// never makes the key.
    fn decrypt(
        &self,
        bound: &[u8],
        nonce: &[u8],
        sealed: &[u8],
    ) -> Result<Vec<u8>, CredentialError>;
}

/// The credentials in `folder`, sealed by `sealer`.
pub struct SealedFiles<S> {
    folder: PathBuf,
    sealer: S,
}

impl<S: Sealer> SealedFiles<S> {
    pub fn new(folder: PathBuf, sealer: S) -> Self {
        Self { folder, sealer }
    }

    #[cfg(test)]
    pub fn sealer(&self) -> &S {
        &self.sealer
    }

    fn kind_folder(&self, kind: CredentialKind) -> PathBuf {
        self.folder.join(kind.name())
    }

    fn path(&self, kind: CredentialKind, name: &str) -> PathBuf {
        let hex: String = name.bytes().map(|byte| format!("{byte:02x}")).collect();
        self.kind_folder(kind).join(format!("{hex}{SEALED_SUFFIX}"))
    }

    /// Whether any credential of any kind is sealed here: all of them are
    /// under the one key.
    fn holds_any(&self) -> Result<bool, CredentialError> {
        for kind in CredentialKind::ALL {
            let entries = match fs::read_dir(self.kind_folder(kind)) {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(refused(&error)),
            };
            for entry in entries {
                let entry = entry.map_err(|error| refused(&error))?;
                if entry.file_name().to_str().and_then(name_of).is_some() {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// The key, made only while nothing is sealed under one.
    fn prepare(&self) -> Result<(), CredentialError> {
        let holds = self.holds_any()?;
        match self.sealer.ready(!holds) {
            // Beside sealed files the store is here: failing, not missing.
            Err(CredentialError::Unavailable(code)) if holds => Err(CredentialError::Refused(code)),
            outcome => outcome,
        }
    }

    fn seal(
        &self,
        kind: CredentialKind,
        name: &str,
        plain: &[u8],
    ) -> Result<Vec<u8>, CredentialError> {
        let (nonce, sealed) = self.sealer.encrypt(&bound(kind, name), plain)?;
        if nonce.len() != NONCE_BYTES || sealed.len() != plain.len() + TAG_BYTES {
            return Err(CredentialError::Refused(UNNUMBERED));
        }
        let mut file = Vec::with_capacity(1 + NONCE_BYTES + sealed.len());
        file.push(LAYOUT);
        file.extend_from_slice(&nonce);
        file.extend_from_slice(&sealed);
        Ok(file)
    }

    fn open(
        &self,
        kind: CredentialKind,
        name: &str,
        file: &[u8],
    ) -> Result<Vec<u8>, CredentialError> {
        let Some((&LAYOUT, rest)) = file.split_first() else {
            return Err(CredentialError::NotReadBack);
        };
        if rest.len() < NONCE_BYTES + TAG_BYTES {
            return Err(CredentialError::NotReadBack);
        }
        let (nonce, sealed) = rest.split_at(NONCE_BYTES);
        self.sealer.decrypt(&bound(kind, name), nonce, sealed)
    }
}

/// What a seal is bound to: the layout, the kind and the name it is kept
/// under.
fn bound(kind: CredentialKind, name: &str) -> Vec<u8> {
    let mut bound = vec![LAYOUT];
    bound.extend_from_slice(b"dure-credential\0");
    bound.extend_from_slice(kind.name().as_bytes());
    bound.push(0);
    bound.extend_from_slice(name.as_bytes());
    bound
}

/// The name a file of this store is kept under, if it is one: only the
/// lowercase hex [`SealedFiles::path`] writes.
fn name_of(file: &str) -> Option<String> {
    let hex = file.strip_suffix(SEALED_SUFFIX)?;
    if hex.len() % 2 != 0
        || !hex
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok()
}

/// The file system's refusal, with its error number where it has one.
fn refused(error: &io::Error) -> CredentialError {
    CredentialError::Refused(error.raw_os_error().unwrap_or(UNNUMBERED))
}

/// A folder only this app's account can open, where the platform has modes.
fn create_folder(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(folder)
}

fn remove_if_there(path: &Path) -> Result<(), CredentialError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(refused(&error)),
    }
}

impl<S: Sealer> CredentialStore for SealedFiles<S> {
    fn read(&self, kind: CredentialKind, name: &str) -> Result<Option<Vec<u8>>, CredentialError> {
        match fs::read(self.path(kind, name)) {
            Ok(file) => self.open(kind, name, &file).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(refused(&error)),
        }
    }

    fn write(&self, kind: CredentialKind, name: &str, value: &[u8]) -> Result<(), CredentialError> {
        self.prepare()?;
        let file = self.seal(kind, name, value)?;
        create_folder(&self.kind_folder(kind)).map_err(|error| refused(&error))?;
        // Written whole or not at all, at 0600, on disk before it is
        // committed, and never through a link.
        crate::identity_store::write_private_file(&self.path(kind, name), &file).map_err(|error| {
            match error {
                crate::identity_store::IdentityStoreError::Io { source, .. } => refused(&source),
                _ => CredentialError::Refused(UNNUMBERED),
            }
        })
    }

    fn remove(&self, kind: CredentialKind, name: &str) -> Result<(), CredentialError> {
        let path = self.path(kind, name);
        let mut staging = path.clone().into_os_string();
        staging.push(STAGING_SUFFIX);
        remove_if_there(&path).and(remove_if_there(Path::new(&staging)))
    }

    /// Only while nothing is sealed: a plain file beside sealed ones would
    /// hold a credential outside the store, and would never move in while it
    /// fails. A folder that cannot be read counts as holding some.
    fn may_keep_in_files(&self) -> bool {
        matches!(self.holds_any(), Ok(false))
    }

    /// Also the ask at start ([`super::platform`]): with no key and none to
    /// be made, there is no store this run. A missing key still lists, so
    /// the files sealed under it can be removed.
    fn names(&self, kind: CredentialKind) -> Result<Vec<String>, CredentialError> {
        match self.prepare() {
            Ok(()) | Err(CredentialError::KeyMissing) => {}
            Err(error) => return Err(error),
        }
        let entries = match fs::read_dir(self.kind_folder(kind)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(refused(&error)),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| refused(&error))?;
            if let Some(name) = entry.file_name().to_str().and_then(name_of) {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }
}

/// A sealer for tests: real AES-256-GCM (`ring`) under a key it holds in
/// memory, which a test can lose or make unreachable.
#[cfg(test)]
pub mod gcm {
    use super::{CredentialError, Sealer, NONCE_BYTES};
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct GcmSealer {
        key: Mutex<Option<[u8; 32]>>,
        /// How many keys were made; each is different.
        pub made: Mutex<u8>,
        nonces: Mutex<u64>,
        /// No key can be reached or made.
        pub unreachable: Mutex<bool>,
    }

    impl GcmSealer {
        /// The key goes, as a keystore can lose one.
        pub fn lose_key(&self) {
            *self.key.lock().unwrap() = None;
        }

        fn key(&self) -> Result<LessSafeKey, CredentialError> {
            if *self.unreachable.lock().unwrap() {
                return Err(CredentialError::Unavailable(-102));
            }
            let bytes = self
                .key
                .lock()
                .unwrap()
                .ok_or(CredentialError::KeyMissing)?;
            Ok(LessSafeKey::new(
                UnboundKey::new(&AES_256_GCM, &bytes).unwrap(),
            ))
        }
    }

    impl Sealer for GcmSealer {
        fn ready(&self, make: bool) -> Result<(), CredentialError> {
            if *self.unreachable.lock().unwrap() {
                return Err(CredentialError::Unavailable(-102));
            }
            let mut key = self.key.lock().unwrap();
            match (key.is_some(), make) {
                (true, _) => Ok(()),
                (false, true) => {
                    let mut made = self.made.lock().unwrap();
                    *made += 1;
                    *key = Some([*made; 32]);
                    Ok(())
                }
                (false, false) => Err(CredentialError::KeyMissing),
            }
        }

        fn encrypt(
            &self,
            bound: &[u8],
            plain: &[u8],
        ) -> Result<(Vec<u8>, Vec<u8>), CredentialError> {
            let key = self.key()?;
            let mut counter = self.nonces.lock().unwrap();
            *counter += 1;
            let mut nonce = [0; NONCE_BYTES];
            nonce[4..].copy_from_slice(&counter.to_be_bytes());
            let mut sealed = plain.to_vec();
            key.seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(bound),
                &mut sealed,
            )
            .unwrap();
            Ok((nonce.to_vec(), sealed))
        }

        fn decrypt(
            &self,
            bound: &[u8],
            nonce: &[u8],
            sealed: &[u8],
        ) -> Result<Vec<u8>, CredentialError> {
            let key = self.key()?;
            let nonce = Nonce::try_assume_unique_for_key(nonce)
                .map_err(|_| CredentialError::NotReadBack)?;
            let mut opened = sealed.to_vec();
            let plain = key
                .open_in_place(nonce, Aad::from(bound), &mut opened)
                .map_err(|_| CredentialError::NotReadBack)?;
            Ok(plain.to_vec())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::gcm::GcmSealer;
    use super::*;
    use crate::credential_store::{keep, none_now, platform, testing};

    fn store(folder: &Path) -> SealedFiles<GcmSealer> {
        SealedFiles::new(folder.join("credentials"), GcmSealer::default())
    }

    fn every_file(folder: &Path) -> Vec<PathBuf> {
        let mut files = Vec::new();
        for kind in fs::read_dir(folder).unwrap() {
            for file in fs::read_dir(kind.unwrap().path()).unwrap() {
                files.push(file.unwrap().path());
            }
        }
        files.sort();
        files
    }

    fn contains(bytes: &[u8], part: &[u8]) -> bool {
        bytes.windows(part.len()).any(|window| window == part)
    }

    #[test]
    fn keeps_each_credential_sealed_in_its_kinds_folder() {
        let folder = tempfile::tempdir().unwrap();
        let store = store(folder.path());
        let names = ["../../escape", "SHA256:aB/c+d=", "pairing-identity.key"];
        for name in names {
            keep(&store, CredentialKind::SshKey, name, b"secret key").unwrap();
        }
        keep(&store, CredentialKind::ComputerToken, names[0], b"token-1").unwrap();

        let mut sorted = names.map(String::from).to_vec();
        sorted.sort();
        assert_eq!(store.names(CredentialKind::SshKey).unwrap(), sorted);
        assert_eq!(
            store.names(CredentialKind::ComputerToken).unwrap(),
            [names[0]]
        );
        let credentials = folder.path().join("credentials");
        let files = every_file(&credentials);
        assert_eq!(files.len(), 4);
        for file in files {
            let parent = file.parent().unwrap();
            assert!(
                parent == credentials.join("ssh-key")
                    || parent == credentials.join("computer-token"),
                "{}",
                file.display()
            );
            let bytes = fs::read(&file).unwrap();
            assert_eq!(bytes[0], LAYOUT);
            assert!(!contains(&bytes, b"secret key"));
            assert!(!contains(&bytes, b"token-1"));
        }
        assert_eq!(
            store.read(CredentialKind::SshKey, names[1]),
            Ok(Some(b"secret key".to_vec()))
        );
        assert_eq!(*store.sealer.made.lock().unwrap(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn only_this_apps_account_can_open_them() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let store = store(folder.path());
        keep(
            &store,
            CredentialKind::SshKey,
            "pairing-identity.key",
            b"key",
        )
        .unwrap();
        let path = store.path(CredentialKind::SshKey, "pairing-identity.key");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }

    #[test]
    fn a_file_opens_only_as_it_was_sealed() {
        let folder = tempfile::tempdir().unwrap();
        let store = store(folder.path());
        keep(
            &store,
            CredentialKind::ComputerToken,
            "SHA256:a",
            b"token-a",
        )
        .unwrap();
        keep(
            &store,
            CredentialKind::ComputerToken,
            "SHA256:b",
            b"token-b",
        )
        .unwrap();
        let path_a = store.path(CredentialKind::ComputerToken, "SHA256:a");
        let sealed = fs::read(&path_a).unwrap();
        let unread = |kind, name: &str, bytes: &[u8]| {
            let path = store.path(kind, name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            assert_eq!(
                store.read(kind, name),
                Err(CredentialError::NotReadBack),
                "{name}"
            );
        };

        // Over another computer's token, or as the other kind.
        unread(CredentialKind::ComputerToken, "SHA256:b", &sealed);
        unread(CredentialKind::SshKey, "SHA256:a", &sealed);
        // Changed anywhere, cut short, or of another layout.
        let mut changed = sealed.clone();
        *changed.last_mut().unwrap() ^= 1;
        unread(CredentialKind::ComputerToken, "SHA256:a", &changed);
        let mut nonce = sealed.clone();
        nonce[1] ^= 1;
        unread(CredentialKind::ComputerToken, "SHA256:a", &nonce);
        unread(
            CredentialKind::ComputerToken,
            "SHA256:a",
            &sealed[..sealed.len() - 1],
        );
        unread(
            CredentialKind::ComputerToken,
            "SHA256:a",
            &sealed[..1 + NONCE_BYTES + TAG_BYTES - 1],
        );
        let mut layout = sealed.clone();
        layout[0] = 2;
        unread(CredentialKind::ComputerToken, "SHA256:a", &layout);
        // Not sealed at all.
        unread(CredentialKind::ComputerToken, "SHA256:a", b"token-a");
        unread(CredentialKind::ComputerToken, "SHA256:a", b"");

        fs::write(&path_a, &sealed).unwrap();
        assert_eq!(
            store.read(CredentialKind::ComputerToken, "SHA256:a"),
            Ok(Some(b"token-a".to_vec()))
        );
    }

    #[test]
    fn a_lost_key_is_never_made_again_over_sealed_files() {
        let folder = tempfile::tempdir().unwrap();
        let store = store(folder.path());
        keep(
            &store,
            CredentialKind::SshKey,
            "pairing-identity.key",
            b"key",
        )
        .unwrap();
        store.sealer.lose_key();

        // Read or written: the store says the key is missing, and makes
        // none. Listing needs no key.
        assert_eq!(
            store.names(CredentialKind::SshKey),
            Ok(vec!["pairing-identity.key".to_string()])
        );
        assert_eq!(store.names(CredentialKind::ComputerToken), Ok(Vec::new()));
        assert_eq!(
            store.read(CredentialKind::SshKey, "pairing-identity.key"),
            Err(CredentialError::KeyMissing)
        );
        assert_eq!(
            store.write(CredentialKind::ComputerToken, "SHA256:a", b"token"),
            Err(CredentialError::KeyMissing)
        );
        assert_eq!(*store.sealer.made.lock().unwrap(), 1);

        // Once nothing is sealed under the old key, a new one is made.
        store
            .remove(CredentialKind::SshKey, "pairing-identity.key")
            .unwrap();
        keep(
            &store,
            CredentialKind::SshKey,
            "pairing-identity.key",
            b"new",
        )
        .unwrap();
        assert_eq!(*store.sealer.made.lock().unwrap(), 2);
    }

    #[test]
    fn a_lost_keys_files_are_cleared_like_any_and_then_a_new_key_seals() {
        let folder = tempfile::tempdir().unwrap();
        let credentials: &'static SealedFiles<GcmSealer> =
            Box::leak(Box::new(store(folder.path())));
        keep(
            credentials,
            CredentialKind::ComputerToken,
            "SHA256:a",
            b"token-a",
        )
        .unwrap();
        keep(
            credentials,
            CredentialKind::SshKey,
            "pairing-identity.key",
            b"key",
        )
        .unwrap();
        credentials.sealer.lose_key();

        // The run keeps to the store, and a reset's clear removes what the
        // lost key sealed, though nothing of it can be read.
        let _store = testing::use_store(credentials);
        assert!(platform(CredentialKind::SshKey).is_some());
        let config = folder.path().join("config");
        assert_eq!(crate::credential_store::forget_all(&config), Ok(()));
        assert!(every_file(&folder.path().join("credentials")).is_empty());

        keep(
            credentials,
            CredentialKind::ComputerToken,
            "SHA256:b",
            b"token-b",
        )
        .unwrap();
        assert_eq!(*credentials.sealer.made.lock().unwrap(), 2);
        assert_eq!(
            credentials.read(CredentialKind::ComputerToken, "SHA256:b"),
            Ok(Some(b"token-b".to_vec()))
        );
    }

    #[test]
    fn a_keystore_failing_beside_sealed_files_is_refused_not_missing() {
        let folder = tempfile::tempdir().unwrap();
        let credentials: &'static SealedFiles<GcmSealer> =
            Box::leak(Box::new(store(folder.path())));
        keep(
            credentials,
            CredentialKind::SshKey,
            "pairing-identity.key",
            b"key",
        )
        .unwrap();
        *credentials.sealer.unreachable.lock().unwrap() = true;
        assert_eq!(
            credentials.names(CredentialKind::SshKey),
            Err(CredentialError::Refused(-102))
        );
        // So a run that starts now keeps to the store, and mints no key
        // into a file beside the sealed one.
        let _store = testing::use_store(credentials);
        assert!(platform(CredentialKind::SshKey).is_some());
        assert!(!none_now(CredentialKind::SshKey));
    }

    #[test]
    fn a_keystore_failing_before_anything_is_sealed_leaves_the_run_to_files() {
        let folder = tempfile::tempdir().unwrap();
        let credentials: &'static SealedFiles<GcmSealer> =
            Box::leak(Box::new(store(folder.path())));
        *credentials.sealer.unreachable.lock().unwrap() = true;
        let _store = testing::use_store(credentials);
        assert!(platform(CredentialKind::SshKey).is_none());
        assert!(none_now(CredentialKind::SshKey));
        assert_eq!(*credentials.sealer.made.lock().unwrap(), 0);
    }

    #[test]
    fn removing_and_listing_what_is_not_there_is_not_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let store = store(folder.path());
        assert_eq!(store.names(CredentialKind::SshKey), Ok(Vec::new()));
        assert_eq!(store.read(CredentialKind::SshKey, "a.key"), Ok(None));
        assert_eq!(store.remove(CredentialKind::SshKey, "a.key"), Ok(()));

        keep(&store, CredentialKind::SshKey, "a.key", b"key").unwrap();
        // A staged write left by a stop mid-write is not a credential, and
        // goes with it.
        let staged = store
            .kind_folder(CredentialKind::SshKey)
            .join("612e6b6579.sealed.new");
        fs::write(&staged, b"partial").unwrap();
        assert_eq!(
            store.names(CredentialKind::SshKey),
            Ok(vec!["a.key".to_string()])
        );
        store.remove(CredentialKind::SshKey, "a.key").unwrap();
        assert_eq!(store.read(CredentialKind::SshKey, "a.key"), Ok(None));
        assert!(!staged.exists());
    }

    #[test]
    fn names_round_trip_through_their_files_and_nothing_else_is_one() {
        for name in ["", "a", "한글.key", "SHA256:x/y"] {
            let file = format!(
                "{}{SEALED_SUFFIX}",
                name.bytes()
                    .map(|byte| format!("{byte:02x}"))
                    .collect::<String>()
            );
            assert_eq!(name_of(&file).as_deref(), Some(name), "{name}");
        }
        for file in [
            "zz.sealed",
            "6.sealed",
            "61.key",
            "ff.sealed",
            "6A.sealed",
            "+1.sealed",
        ] {
            assert_eq!(name_of(file), None, "{file}");
        }
    }
}
