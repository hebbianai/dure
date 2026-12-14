//! The key each consent is sealed with (#1799): 32 random bytes only this
//! backend keeps, replaced whenever the consents change, so that no row
//! from before a change can hold again.
//! - A release-signed backend on macOS keeps it in the account's login
//!   keychain, by path, under a name of its own backend folder. Other
//!   programs can't read it without the system asking the person.
//! - Any other build keeps it in a file in its backend folder that only
//!   this account can read: a development or test build never touches the
//!   person's keychain.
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
    /// A keychain, by path, and this backend folder's name in it. The path
    /// is `None` when the account's home can't be found, and then there is
    /// no key.
    #[cfg(target_os = "macos")]
    Keychain {
        path: Option<PathBuf>,
        account: String,
    },
    /// A file, readable by this account only.
    File(PathBuf),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KeyError {
    /// No key has been made, or it was taken away.
    Missing,
    /// It can't be read or written now: a locked keychain, an item another
    /// build made that this one may not read, or a file it can't use.
    Unavailable,
}

pub(crate) const KEY_BYTES: usize = 32;
pub(crate) type Key = [u8; KEY_BYTES];

impl ConsentKeys {
    /// The login keychain for a release-signed backend on macOS; a file in
    /// the backend's own folder for every other build.
    pub(crate) fn of_this_build(backend_root: &Path) -> Self {
        let file = Self::File(backend_root.join("client-link-consent.key"));
        #[cfg(target_os = "macos")]
        if keychain::release_signed() {
            return Self::Keychain {
                path: crate::owner_write_access::account_home().map(|home| {
                    home.join("Library")
                        .join("Keychains")
                        .join("login.keychain-db")
                }),
                account: keychain::account_of(backend_root),
            };
        }
        file
    }

    /// The key, if one was made and can be read now. Blocks.
    pub(crate) fn read(&self) -> Result<Key, KeyError> {
        match self {
            // An item of another length is not this backend's.
            #[cfg(target_os = "macos")]
            Self::Keychain { path, account } => {
                Key::try_from(keychain::read(path.as_deref(), account)?.as_slice())
                    .map_err(|_| KeyError::Unavailable)
            }
            // A file of another length is no key: the next consent makes
            // one in its place.
            Self::File(path) => match std::fs::read(path) {
                Ok(bytes) => Key::try_from(bytes.as_slice()).map_err(|_| KeyError::Missing),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    Err(KeyError::Missing)
                }
                Err(_) => Err(KeyError::Unavailable),
            },
        }
    }

    /// Puts `next` in place of `current`, the key this backend read, or
    /// none. Blocks.
    pub(crate) fn replace(&self, current: Option<&Key>, next: &Key) -> Result<(), KeyError> {
        match self {
            #[cfg(target_os = "macos")]
            Self::Keychain { path, account } => {
                keychain::replace(path.as_deref(), account, current.is_some(), next)
            }
            Self::File(path) => {
                let _ = current;
                replace_file(path, next)
            }
        }
    }

    /// Where the key is kept, for a person reading why it can't be used.
    pub(crate) fn place(&self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            Self::Keychain { .. } => "the login keychain",
            Self::File(_) => "its key file",
        }
    }
}

/// Writes `key` to a new file beside `path`, then renames it over `path`, so
/// that the key is always whole: an old one or the new one.
fn replace_file(path: &Path, key: &Key) -> Result<(), KeyError> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let folder = path.parent().ok_or(KeyError::Unavailable)?;
    let next = path.with_extension("key.next");
    let _ = std::fs::remove_file(&next);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&next)
        .and_then(|mut file| {
            file.write_all(key)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&next, path))
        .and_then(|()| std::fs::File::open(folder)?.sync_all());
    if written.is_err() {
        let _ = std::fs::remove_file(&next);
    }
    written.map_err(|_| KeyError::Unavailable)
}

#[cfg(target_os = "macos")]
mod keychain {
    use std::fmt::Write as _;
    use std::path::Path;
    use std::sync::{Mutex, PoisonError};

    use security_framework::item::{ItemClass, ItemSearchOptions};
    use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement};
    use security_framework::os::macos::keychain::SecKeychain;
    use sha2::{Digest as _, Sha256};

    use super::KeyError;

    const SERVICE: &str = "dure.backend.client-link";
    const ITEM_NOT_FOUND: i32 = -25300;

    /// A release of the backend: Developer ID, this team, this program. An
    /// item's access list names the signature of the build that made it, so
    /// only a build nobody else can make keeps its key in the keychain.
    const RELEASE: &str = concat!(
        "identifier \"dure-control-plane\" and anchor apple generic",
        " and certificate 1[field.1.2.840.113635.100.6.2.6]",
        " and certificate leaf[field.1.2.840.113635.100.6.1.13]",
        " and certificate leaf[subject.OU] = \"8L5WFHS4F9\"",
    );

    /// Keychain calls one at a time: turning the system's dialogs off holds
    /// for the whole process, and turning them back on must not happen
    /// while another call runs.
    static QUIET: Mutex<()> = Mutex::new(());

    pub(super) fn release_signed() -> bool {
        let Ok(requirement) = RELEASE.parse::<SecRequirement>() else {
            return false;
        };
        SecCode::for_self(Flags::NONE)
            .and_then(|code| code.check_validity(Flags::NONE, &requirement))
            .is_ok()
    }

    /// The item's name for one backend folder: each Dure home keeps its
    /// own consents, and so its own key.
    pub(super) fn account_of(backend_root: &Path) -> String {
        let digest = Sha256::digest(backend_root.as_os_str().as_encoded_bytes());
        let mut account = String::from("consent-key ");
        for byte in &digest[..8] {
            let _ = write!(account, "{byte:02x}");
        }
        account
    }

    /// The keychain at `path`, never the default another program may have
    /// set, with the system's dialogs off until the result is dropped: an
    /// item this backend may not read, or a locked keychain, is an error,
    /// never a question on the person's screen.
    fn quietly<T>(
        path: Option<&Path>,
        call: impl FnOnce(&SecKeychain) -> Result<T, KeyError>,
    ) -> Result<T, KeyError> {
        let Some(path) = path.filter(|path| path.is_file()) else {
            return Err(KeyError::Unavailable);
        };
        let _one = QUIET.lock().unwrap_or_else(PoisonError::into_inner);
        let keychain = SecKeychain::open(path).map_err(|_| KeyError::Unavailable)?;
        let _quiet = SecKeychain::disable_user_interaction().map_err(|_| KeyError::Unavailable)?;
        call(&keychain)
    }

    pub(super) fn read(path: Option<&Path>, account: &str) -> Result<Vec<u8>, KeyError> {
        quietly(path, |keychain| {
            match keychain.find_generic_password(SERVICE, account) {
                Ok((secret, _item)) => Ok(secret.to_vec()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Err(KeyError::Missing),
                Err(_) => Err(KeyError::Unavailable),
            }
        })
    }

    /// Removes the item this backend read, if it read one, and adds the new
    /// key, trusted by this program alone. It never writes into an item.
    pub(super) fn replace(
        path: Option<&Path>,
        account: &str,
        had_one: bool,
        key: &[u8],
    ) -> Result<(), KeyError> {
        quietly(path, |keychain| {
            if had_one {
                match ItemSearchOptions::new()
                    .class(ItemClass::generic_password())
                    .keychains(std::slice::from_ref(keychain))
                    .service(SERVICE)
                    .account(account)
                    .delete()
                {
                    Ok(()) => {}
                    Err(error) if error.code() == ITEM_NOT_FOUND => {}
                    Err(_) => return Err(KeyError::Unavailable),
                }
            }
            keychain
                .add_generic_password(SERVICE, account, key)
                .map_err(|_| KeyError::Unavailable)
        })
    }

    #[cfg(test)]
    mod tests {
        use security_framework::os::macos::keychain::CreateOptions;

        use super::super::{ConsentKeys, KeyError};
        use super::*;

        /// A keychain of the test's own, in a scratch folder: never the
        /// person's login keychain.
        #[test]
        fn a_scratch_keychain_keeps_one_key_and_replaces_it() {
            let scratch = tempfile::tempdir().unwrap();
            let path = scratch.path().join("consent-test.keychain-db");
            CreateOptions::new()
                .password("scratch")
                .create(&path)
                .unwrap()
                .unlock(Some("scratch"))
                .unwrap();
            let keys = ConsentKeys::Keychain {
                path: Some(path),
                account: account_of(scratch.path()),
            };
            assert_eq!(keys.read(), Err(KeyError::Missing));
            keys.replace(None, &[1; 32]).unwrap();
            assert_eq!(keys.read(), Ok([1; 32]));
            // A second key where one is kept is never added beside it.
            assert_eq!(keys.replace(None, &[2; 32]), Err(KeyError::Unavailable));
            keys.replace(Some(&[1; 32]), &[3; 32]).unwrap();
            assert_eq!(keys.read(), Ok([3; 32]));
        }

        #[test]
        fn no_keychain_is_no_key_and_a_test_build_keeps_none() {
            let scratch = tempfile::tempdir().unwrap();
            for keys in [
                ConsentKeys::Keychain {
                    path: None,
                    account: "a".into(),
                },
                ConsentKeys::Keychain {
                    path: Some(scratch.path().join("absent.keychain-db")),
                    account: "a".into(),
                },
            ] {
                assert_eq!(keys.read(), Err(KeyError::Unavailable));
                assert_eq!(keys.replace(None, &[1; 32]), Err(KeyError::Unavailable));
            }
            assert!(RELEASE.parse::<SecRequirement>().is_ok());
            assert!(!release_signed());
            assert!(matches!(
                ConsentKeys::of_this_build(scratch.path()),
                ConsentKeys::File(_)
            ));
            assert_ne!(account_of(Path::new("/a")), account_of(Path::new("/b")));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn a_file_keeps_one_whole_key_only_this_account_reads() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("client-link-consent.key");
        let keys = ConsentKeys::File(path.clone());
        assert_eq!(keys.read(), Err(KeyError::Missing));
        keys.replace(None, &[1; 32]).unwrap();
        assert_eq!(keys.read(), Ok([1; 32]));
        keys.replace(Some(&[1; 32]), &[2; 32]).unwrap();
        assert_eq!(keys.read(), Ok([2; 32]));
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A key file left short by something else is no key.
        std::fs::write(&path, b"short").unwrap();
        assert_eq!(keys.read(), Err(KeyError::Missing));
        // Replacing it makes it whole again, without a leftover beside it.
        keys.replace(None, &[3; 32]).unwrap();
        assert_eq!(keys.read(), Ok([3; 32]));
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
    }
}
