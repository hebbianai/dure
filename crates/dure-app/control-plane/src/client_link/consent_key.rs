//! The key each consent is sealed with (#1799): 32 random bytes, replaced
//! whenever the consents change, so that no row from before a change can
//! hold again.
//! - A release-signed backend on macOS keeps it in the account's login
//!   keychain, by path, under a name of its own backend folder. Only that
//!   build reads it without the system asking the person. Any program
//!   running as the person can still delete the item and add one of its
//!   own, and seal rows with that; Dure's keychain access group, which
//!   entitled releases will bring, closes that (#1441). The login keychain
//!   is the account's own, found from the account database, so a release
//!   build run with a disposable `HOME` still uses it: a release-build QA
//!   run gives no consent, or deletes its folder's item when it ends.
//! - Every other build (development, tests, Linux and Windows) keeps it in
//!   a file in its backend folder that only this account can read. Any
//!   program running as the person can read that file, so there the seal
//!   only stops a row written without reading the key. A development or
//!   test build never touches the person's keychain.
//!
//! A key that couldn't be replaced when a consent was withdrawn is retired
//! by a marker file beside it: until the next change replaces it, there is
//! no key and nothing holds.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

/// Where this backend keeps its consent key, and the marker that retires it.
#[derive(Clone, Debug)]
pub(crate) struct ConsentKeys {
    place: Place,
    retired: PathBuf,
}

#[derive(Clone, Debug)]
enum Place {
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
    /// It can't be read or written now: a locked keychain, an item another
    /// build made that this one may not read, or a file it can't use.
    Unavailable,
}

/// Why a key wasn't swapped.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SwapError {
    /// The key is as it was: it couldn't be read, or wasn't the one read.
    Untouched,
    /// The old key may be gone: there is no key, or a new one that may not
    /// last.
    Gone,
}

pub(crate) const KEY_BYTES: usize = 32;
pub(crate) type Key = [u8; KEY_BYTES];

/// Swaps of a file key, one at a time in this process.
static FILE_SWAPS: Mutex<()> = Mutex::new(());

impl ConsentKeys {
    /// The login keychain for a release-signed backend on macOS; a file in
    /// the backend's own folder for every other build.
    pub(crate) fn of_this_build(backend_root: &Path) -> Self {
        #[cfg(target_os = "macos")]
        if keychain::release_signed() {
            return Self {
                place: Place::Keychain {
                    path: crate::owner_write_access::account::home().map(|home| {
                        home.join("Library")
                            .join("Keychains")
                            .join("login.keychain-db")
                    }),
                    account: keychain::account_of(backend_root),
                },
                retired: retired_in(backend_root),
            };
        }
        Self::in_folder(backend_root)
    }

    /// A key file in `backend_root`.
    pub(crate) fn in_folder(backend_root: &Path) -> Self {
        Self {
            place: Place::File(backend_root.join("client-link-consent.key")),
            retired: retired_in(backend_root),
        }
    }

    /// The key kept now, `None` when none was made or it is damaged. Blocks.
    pub(crate) fn stored(&self) -> Result<Option<Key>, KeyError> {
        match &self.place {
            // An item of another length is not this backend's.
            #[cfg(target_os = "macos")]
            Place::Keychain { path, account } => keychain::read(path.as_deref(), account)?
                .map(|bytes| Key::try_from(bytes.as_slice()).map_err(|_| KeyError::Unavailable))
                .transpose(),
            // A file of another length is no key: the next change makes one
            // in its place.
            Place::File(path) => match read_key(path) {
                Ok(bytes) => Ok(Key::try_from(bytes.as_slice()).ok()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(_) => Err(KeyError::Unavailable),
            },
        }
    }

    /// The key consents are sealed under now: none while it is retired.
    /// Blocks.
    pub(crate) fn usable(&self) -> Result<Option<Key>, KeyError> {
        if self.is_retired() {
            return Ok(None);
        }
        self.stored()
    }

    /// Whether the key is retired: anything at the marker's path, or a path
    /// that can't be looked at, counts as retired.
    pub(crate) fn is_retired(&self) -> bool {
        match std::fs::symlink_metadata(&self.retired) {
            Ok(_) => true,
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        }
    }

    /// Retires the key kept now, durably: until the next change replaces
    /// it, nothing holds. The marker is a regular file of this account's,
    /// never followed through a link. Whether it exists after a failure is
    /// [`Self::is_retired`]'s to say. Blocks.
    pub(crate) fn retire(&self) -> Result<(), KeyError> {
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt as _;
        let folder = self.retired.parent().ok_or(KeyError::Unavailable)?;
        #[cfg(windows)]
        let file = crate::private_record::open_private_lock(&self.retired)
            .map_err(|_| KeyError::Unavailable)?;
        #[cfg(unix)]
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(&self.retired)
            .map_err(|_| KeyError::Unavailable)?;
        if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Err(KeyError::Unavailable);
        }
        file.sync_all()
            .and_then(|()| crate::private_record::sync_directory(folder))
            .map_err(|_| KeyError::Unavailable)
    }

    /// Ends the retirement, once a new key and the consents under it are
    /// kept. Blocks.
    pub(crate) fn reinstate(&self) -> Result<(), KeyError> {
        match std::fs::remove_file(&self.retired) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(KeyError::Unavailable),
        }
    }

    /// Puts `next` in place of the key kept now, only if that is still
    /// `expected`, read again first. Blocks.
    pub(crate) fn swap(&self, expected: Option<&Key>, next: &Key) -> Result<(), SwapError> {
        match &self.place {
            #[cfg(target_os = "macos")]
            Place::Keychain { path, account } => {
                keychain::swap(path.as_deref(), account, expected.map(|key| &key[..]), next)
            }
            Place::File(path) => {
                let _one = FILE_SWAPS.lock().unwrap_or_else(PoisonError::into_inner);
                if self.stored().map_err(|_| SwapError::Untouched)?.as_ref() != expected {
                    return Err(SwapError::Untouched);
                }
                replace_file(path, next)
            }
        }
    }

    /// Where the key is kept, for a person reading why it can't be used.
    pub(crate) fn place(&self) -> &'static str {
        match &self.place {
            #[cfg(target_os = "macos")]
            Place::Keychain { .. } => "the login keychain",
            Place::File(_) => "its key file",
        }
    }
}

fn read_key(path: &Path) -> std::io::Result<Vec<u8>> {
    #[cfg(unix)]
    return std::fs::read(path);
    #[cfg(windows)]
    {
        use std::io::Read;
        let file = crate::private_record::open_for_read(path)?;
        if !crate::private_record::private_file(&dure_private_files::Entry::of(&file)?) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        // One byte beyond the key distinguishes a longer, damaged file.
        let mut bytes = Vec::new();
        file.take(KEY_BYTES as u64 + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    }
}

fn retired_in(backend_root: &Path) -> PathBuf {
    backend_root.join("client-link-consent.retired")
}

/// Writes `key` to a new file beside `path`, then renames it over `path`, so
/// that the key is always whole: the old one or the new one. Before the
/// rename nothing changed; after it, the old key may be gone even when the
/// rename didn't reach the disk.
fn replace_file(path: &Path, key: &Key) -> Result<(), SwapError> {
    use std::io::Write as _;
    let folder = path.parent().ok_or(SwapError::Untouched)?;
    let next = path.with_extension("key.next");
    let _ = std::fs::remove_file(&next);
    let written = crate::private_record::create_without_following(&next)
        .and_then(|mut file| {
            file.write_all(key)?;
            file.sync_all()
        })
        .and_then(|()| crate::private_record::replace(&next, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&next);
        return Err(SwapError::Untouched);
    }
    crate::private_record::sync_directory(folder).map_err(|_| SwapError::Gone)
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

    use super::{KeyError, SwapError};

    const SERVICE: &str = "dure.backend.client-link";
    const ITEM_NOT_FOUND: i32 = -25300;

    /// An item's access list names the signature of the build that made
    /// it, so only a build nobody else can make keeps its key in the
    /// keychain.
    pub(super) use dure_backend_client::peer::RELEASE;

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

    /// The item's name for one backend folder, however its path is spelled:
    /// each Dure home keeps its own consents, and so its own key.
    pub(super) fn account_of(backend_root: &Path) -> String {
        let folder =
            dunce::canonicalize(backend_root).unwrap_or_else(|_| backend_root.to_path_buf());
        let digest = Sha256::digest(folder.as_os_str().as_encoded_bytes());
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
    fn quietly<T, E>(
        path: Option<&Path>,
        unavailable: E,
        call: impl FnOnce(&SecKeychain) -> Result<T, E>,
    ) -> Result<T, E> {
        let Some(path) = path.filter(|path| path.is_file()) else {
            return Err(unavailable);
        };
        let _one = QUIET.lock().unwrap_or_else(PoisonError::into_inner);
        let Ok(keychain) = SecKeychain::open(path) else {
            return Err(unavailable);
        };
        let Ok(_quiet) = SecKeychain::disable_user_interaction() else {
            return Err(unavailable);
        };
        call(&keychain)
    }

    fn find(keychain: &SecKeychain, account: &str) -> Result<Option<Vec<u8>>, KeyError> {
        match keychain.find_generic_password(SERVICE, account) {
            Ok((secret, _item)) => Ok(Some(secret.to_vec())),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err(KeyError::Unavailable),
        }
    }

    pub(super) fn read(path: Option<&Path>, account: &str) -> Result<Option<Vec<u8>>, KeyError> {
        quietly(path, KeyError::Unavailable, |keychain| {
            find(keychain, account)
        })
    }

    /// Reads the item again; only if it is still `expected` removes it and
    /// adds `next`, trusted by this program alone. It never writes into an
    /// item.
    pub(super) fn swap(
        path: Option<&Path>,
        account: &str,
        expected: Option<&[u8]>,
        next: &[u8],
    ) -> Result<(), SwapError> {
        quietly(path, SwapError::Untouched, |keychain| {
            let found = find(keychain, account).map_err(|_| SwapError::Untouched)?;
            if found.as_deref() != expected {
                return Err(SwapError::Untouched);
            }
            let gone = if found.is_some() {
                ItemSearchOptions::new()
                    .class(ItemClass::generic_password())
                    .keychains(std::slice::from_ref(keychain))
                    .service(SERVICE)
                    .account(account)
                    .delete()
                    .map_err(|_| SwapError::Untouched)?;
                SwapError::Gone
            } else {
                SwapError::Untouched
            };
            keychain
                .add_generic_password(SERVICE, account, next)
                .map_err(|_| gone)
        })
    }

    #[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
    #[cfg(test)]
    mod tests {
        use security_framework::os::macos::keychain::CreateOptions;

        use super::super::{ConsentKeys, Place, SwapError};
        use super::*;

        /// A keychain of the test's own, in a scratch folder: never the
        /// person's login keychain.
        #[test]
        fn a_scratch_keychain_swaps_only_the_key_it_read() {
            let scratch = tempfile::tempdir().unwrap();
            let path = scratch.path().join("consent-test.keychain-db");
            CreateOptions::new()
                .password("scratch")
                .create(&path)
                .unwrap()
                .unlock(Some("scratch"))
                .unwrap();
            let keys = ConsentKeys {
                place: Place::Keychain {
                    path: Some(path),
                    account: account_of(scratch.path()),
                },
                retired: scratch.path().join("retired"),
            };
            assert_eq!(keys.stored(), Ok(None));
            keys.swap(None, &[1; 32]).unwrap();
            assert_eq!(keys.stored(), Ok(Some([1; 32])));
            // A key that isn't the one read is left alone.
            assert_eq!(keys.swap(None, &[2; 32]), Err(SwapError::Untouched));
            assert_eq!(
                keys.swap(Some(&[9; 32]), &[2; 32]),
                Err(SwapError::Untouched)
            );
            keys.swap(Some(&[1; 32]), &[3; 32]).unwrap();
            assert_eq!(keys.stored(), Ok(Some([3; 32])));
        }

        #[test]
        fn no_keychain_is_no_key_and_a_test_build_keeps_none() {
            let scratch = tempfile::tempdir().unwrap();
            for path in [None, Some(scratch.path().join("absent.keychain-db"))] {
                let keys = ConsentKeys {
                    place: Place::Keychain {
                        path,
                        account: "a".into(),
                    },
                    retired: scratch.path().join("retired"),
                };
                assert_eq!(keys.stored(), Err(KeyError::Unavailable));
                assert_eq!(keys.swap(None, &[1; 32]), Err(SwapError::Untouched));
            }
            assert!(RELEASE.parse::<SecRequirement>().is_ok());
            assert!(!release_signed());
            assert!(matches!(
                ConsentKeys::of_this_build(scratch.path()).place,
                Place::File(_)
            ));
            assert_ne!(account_of(Path::new("/a")), account_of(Path::new("/b")));
            let folder = scratch.path().join("x");
            std::fs::create_dir(&folder).unwrap();
            assert_eq!(
                account_of(&scratch.path().join(".").join("x")),
                account_of(&folder)
            );
        }
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn a_file_swaps_only_the_key_it_read_whole_and_private() {
        let scratch = tempfile::tempdir().unwrap();
        let keys = ConsentKeys::in_folder(scratch.path());
        let path = scratch.path().join("client-link-consent.key");
        assert_eq!(keys.stored(), Ok(None));
        keys.swap(None, &[1; 32]).unwrap();
        assert_eq!(keys.stored(), Ok(Some([1; 32])));
        assert_eq!(keys.swap(None, &[2; 32]), Err(SwapError::Untouched));
        keys.swap(Some(&[1; 32]), &[2; 32]).unwrap();
        assert_eq!(keys.stored(), Ok(Some([2; 32])));
        assert!(dure_private_files::Entry::at(&path).unwrap().owner_only());
        #[cfg(unix)]
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // A key file left short by something else is no key, and is
        // replaced whole, with nothing left beside it.
        std::fs::write(&path, b"short").unwrap();
        assert_eq!(keys.stored(), Ok(None));
        keys.swap(None, &[3; 32]).unwrap();
        assert_eq!(keys.stored(), Ok(Some([3; 32])));
        assert_eq!(std::fs::read_dir(scratch.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_retired_key_is_no_key_until_reinstated() {
        let scratch = tempfile::tempdir().unwrap();
        let keys = ConsentKeys::in_folder(scratch.path());
        keys.swap(None, &[1; 32]).unwrap();
        keys.retire().unwrap();
        keys.retire().unwrap();
        assert_eq!(keys.usable(), Ok(None));
        assert_eq!(keys.stored(), Ok(Some([1; 32])));
        keys.reinstate().unwrap();
        keys.reinstate().unwrap();
        assert_eq!(keys.usable(), Ok(Some([1; 32])));
    }

    /// Anything at the marker's path retires the key, and the marker is
    /// never made through a link.
    #[cfg(unix)]
    #[test]
    fn anything_at_the_marker_retires_the_key() {
        let scratch = tempfile::tempdir().unwrap();
        let keys = ConsentKeys::in_folder(scratch.path());
        let marker = scratch.path().join("client-link-consent.retired");
        std::os::unix::fs::symlink(scratch.path().join("elsewhere"), &marker).unwrap();
        assert!(keys.is_retired());
        assert_eq!(keys.retire(), Err(KeyError::Unavailable));
        assert!(!scratch.path().join("elsewhere").exists());
        std::fs::remove_file(&marker).unwrap();
        std::fs::create_dir(&marker).unwrap();
        assert!(keys.is_retired());
        assert_eq!(keys.retire(), Err(KeyError::Unavailable));
    }
}
