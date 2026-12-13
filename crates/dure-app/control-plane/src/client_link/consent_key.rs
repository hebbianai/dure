//! The key each consent is sealed with (#1799): 32 random bytes this backend
//! adds once and never writes over, kept where the backend can read it
//! without asking anyone.
//! - On macOS, a generic password in the account's login keychain, by path,
//!   which other programs can't read without the system asking the person.
//! - Elsewhere, a file only this account can read.
//!
//! It stops a consent written into the backend's store by hand: without the
//! key nobody can seal one. It doesn't stop code running as the same user
//! that deletes the keychain item, adds one of its own and seals rows with
//! it; on macOS that needs Dure's keychain access group, which entitled
//! releases will bring (#1441).

use std::path::{Path, PathBuf};

/// Where this backend keeps its consent key.
#[derive(Clone, Debug)]
pub(crate) enum ConsentKeys {
    /// A keychain, by path: the account's login keychain, or a test's own.
    /// `None` when the account's home can't be found, and then there is no
    /// key.
    #[cfg(target_os = "macos")]
    Keychain(Option<PathBuf>),
    /// A file, made readable by this account only.
    File(PathBuf),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KeyError {
    /// No key has been made, or it was taken away.
    Missing,
    /// One was made first: by this backend, or put there by another program.
    Exists,
    /// It can't be read or made now.
    Unavailable,
}

pub(crate) const KEY_BYTES: usize = 32;
pub(crate) type Key = [u8; KEY_BYTES];

impl ConsentKeys {
    /// The login keychain on macOS; a file in the backend's own folder
    /// anywhere else.
    pub(crate) fn of_this_platform(backend_root: &Path) -> Self {
        #[cfg(target_os = "macos")]
        {
            let _ = backend_root;
            Self::Keychain(crate::owner_write_access::account_home().map(|home| {
                home.join("Library")
                    .join("Keychains")
                    .join("login.keychain-db")
            }))
        }
        #[cfg(not(target_os = "macos"))]
        Self::File(backend_root.join("client-link-consent.key"))
    }

    /// The key, if one was made and can be read now.
    pub(crate) fn read(&self) -> Result<Key, KeyError> {
        let bytes = match self {
            #[cfg(target_os = "macos")]
            Self::Keychain(path) => keychain::read(path.as_deref())?,
            Self::File(path) => match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Err(KeyError::Missing);
                }
                Err(_) => return Err(KeyError::Unavailable),
            },
        };
        Key::try_from(bytes.as_slice()).map_err(|_| KeyError::Unavailable)
    }

    /// Makes a new random key. Never writes over one that exists.
    pub(crate) fn create(&self) -> Result<Key, KeyError> {
        let mut key = [0_u8; KEY_BYTES];
        getrandom::fill(&mut key).map_err(|_| KeyError::Unavailable)?;
        match self {
            #[cfg(target_os = "macos")]
            Self::Keychain(path) => keychain::add(path.as_deref(), &key)?,
            Self::File(path) => {
                use std::io::Write as _;
                use std::os::unix::fs::OpenOptionsExt as _;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path)
                    .map_err(|error| match error.kind() {
                        std::io::ErrorKind::AlreadyExists => KeyError::Exists,
                        _ => KeyError::Unavailable,
                    })?;
                file.write_all(&key)
                    .and_then(|()| file.sync_all())
                    .map_err(|_| KeyError::Unavailable)?;
            }
        }
        Ok(key)
    }
}

#[cfg(target_os = "macos")]
mod keychain {
    use std::path::Path;

    use security_framework::os::macos::keychain::SecKeychain;

    use super::KeyError;

    const SERVICE: &str = "dure.backend.client-link";
    const ACCOUNT: &str = "consent-key";
    const DUPLICATE_ITEM: i32 = -25299;
    const ITEM_NOT_FOUND: i32 = -25300;

    /// The keychain at `path`, never the default another program may have
    /// set. Opening a path that holds no keychain succeeds, and every search
    /// in it then finds nothing.
    fn open(path: Option<&Path>) -> Result<SecKeychain, KeyError> {
        match path {
            Some(path) if path.is_file() => {
                SecKeychain::open(path).map_err(|_| KeyError::Unavailable)
            }
            _ => Err(KeyError::Unavailable),
        }
    }

    /// Read with the system's dialogs turned off: an item this backend may
    /// not read is an error, never a question on the person's screen.
    pub(super) fn read(path: Option<&Path>) -> Result<Vec<u8>, KeyError> {
        let keychain = open(path)?;
        let _quiet = SecKeychain::disable_user_interaction().map_err(|_| KeyError::Unavailable)?;
        match keychain.find_generic_password(SERVICE, ACCOUNT) {
            Ok((secret, _item)) => Ok(secret.to_vec()),
            Err(error) if error.code() == ITEM_NOT_FOUND => Err(KeyError::Missing),
            Err(_) => Err(KeyError::Unavailable),
        }
    }

    /// Adds the item, trusted by this program alone; never updates one.
    pub(super) fn add(path: Option<&Path>, key: &[u8]) -> Result<(), KeyError> {
        let keychain = open(path)?;
        let _quiet = SecKeychain::disable_user_interaction().map_err(|_| KeyError::Unavailable)?;
        keychain
            .add_generic_password(SERVICE, ACCOUNT, key)
            .map_err(|error| match error.code() {
                DUPLICATE_ITEM => KeyError::Exists,
                _ => KeyError::Unavailable,
            })
    }

    #[cfg(test)]
    mod tests {
        use security_framework::os::macos::keychain::CreateOptions;

        use super::super::{ConsentKeys, KeyError};

        /// A keychain of the test's own, in a scratch folder: never the
        /// person's login keychain.
        #[test]
        fn a_scratch_keychain_keeps_one_key_and_never_writes_over_it() {
            let scratch = tempfile::tempdir().unwrap();
            let path = scratch.path().join("consent-test.keychain-db");
            CreateOptions::new()
                .password("scratch")
                .create(&path)
                .unwrap()
                .unlock(Some("scratch"))
                .unwrap();
            let keys = ConsentKeys::Keychain(Some(path));
            assert_eq!(keys.read(), Err(KeyError::Missing));
            let key = keys.create().unwrap();
            assert_eq!(keys.read(), Ok(key));
            assert_eq!(keys.create(), Err(KeyError::Exists));
            assert_eq!(keys.read(), Ok(key));
        }

        #[test]
        fn no_keychain_is_no_key() {
            let scratch = tempfile::tempdir().unwrap();
            for keys in [
                ConsentKeys::Keychain(None),
                ConsentKeys::Keychain(Some(scratch.path().join("absent.keychain-db"))),
            ] {
                assert_eq!(keys.read(), Err(KeyError::Unavailable));
                assert_eq!(keys.create(), Err(KeyError::Unavailable));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn a_file_keeps_one_key_only_this_account_reads() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("client-link-consent.key");
        let keys = ConsentKeys::File(path.clone());
        assert_eq!(keys.read(), Err(KeyError::Missing));
        let key = keys.create().unwrap();
        assert_eq!(keys.read(), Ok(key));
        assert_eq!(keys.create(), Err(KeyError::Exists));
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::write(&path, b"short").unwrap();
        assert_eq!(keys.read(), Err(KeyError::Unavailable));
    }
}
