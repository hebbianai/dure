//! Where this device keeps the private keys of its team organizations.
//!
//! The system's credential store holds them, except in a disposable test
//! root, where a plain file does. How much either protects depends on the
//! build, and the keystore class says it: the class is signed into each
//! device certificate, so the host and every member can see it (contract D0,
//! section 2).
//!
//! A key is kept under a name made of this app home and the key's own public
//! half. Two app homes on one account never look up each other's keys, and a
//! key can't be confused with another one, because nobody else can make the
//! name of a key before it exists.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

use dure_team::id::KeystoreClass;
use dure_team::identity::PublicKey;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const SERVICE: &str = "io.hebbian.ade.team";

/// The variable that lets a build keep keys in a file, and only in a root
/// that is not the person's own (contract D0, ruling 12).
const QA_KEYS_VARIABLE: &str = "DURE_TEAM_QA_KEYS";

/// Where the file store keeps keys, inside the app home it serves.
fn file_directory(root: &Path) -> PathBuf {
    root.join("team").join("qa-keys")
}

/// What stands between a key and another program of the same user. Each has
/// the open name the contract gives it, signed as written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Class {
    /// The system lets only this signed release use the key without asking.
    OsBound,
    /// Any program of this user may be able to read the key.
    OsUnbound,
    /// A plain file in a disposable test root.
    File,
}

impl Class {
    const ALL: [Self; 3] = [Self::OsBound, Self::OsUnbound, Self::File];

    fn spelled(self) -> &'static str {
        match self {
            Self::OsBound => "os_bound",
            Self::OsUnbound => "os_unbound",
            Self::File => "file",
        }
    }

    /// The name a device certificate signs.
    pub fn name(self) -> KeystoreClass {
        KeystoreClass::new(self.spelled()).expect("the contract's classes are names")
    }

    /// The class a recorded name stands for. A name this build does not know
    /// guards nothing it could use.
    pub fn named(name: &KeystoreClass) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|class| class.spelled() == name.as_str())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeystoreError {
    /// Something already has this name. It may not be ours, so it is never
    /// written over.
    Exists,
    /// No key has this name. Another program can delete a key it cannot read.
    Missing,
    /// The credential store refused or could not be reached.
    Unavailable,
}

impl fmt::Display for KeystoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Exists => "a key with this name already exists",
            Self::Missing => "the key is not in the keystore",
            Self::Unavailable => "the keystore is not available",
        })
    }
}

impl std::error::Error for KeystoreError {}

/// The keystore of one app home, as this build may use it.
#[derive(Clone, Debug)]
pub struct Keystore {
    class: Class,
    place: Place,
    /// Stands for the app home in every key's name.
    home: String,
}

#[derive(Clone, Debug)]
enum Place {
    System,
    File(PathBuf),
}

impl Keystore {
    /// The keystore of the app home at `app_root`, as this process was
    /// started: `DURE_TEAM_QA_KEYS=1` picks the file store, but only where
    /// the root is not the one this account has by default.
    pub fn for_app_root(app_root: &Path) -> Result<Self, KeystoreError> {
        Self::choose(
            app_root,
            std::env::var_os(QA_KEYS_VARIABLE).as_deref(),
            crate::app_home::account_app_root().as_deref(),
        )
    }

    pub(super) fn choose(
        app_root: &Path,
        qa_keys: Option<&OsStr>,
        account_root: Option<&Path>,
    ) -> Result<Self, KeystoreError> {
        let root = std::fs::canonicalize(app_root).map_err(|_| KeystoreError::Unavailable)?;
        let home = home_tag(&root);
        // An account whose root can't be found has no disposable roots: the
        // flag then changes nothing.
        let disposable = account_root.is_some_and(|account| !same_place(&root, account));
        if qa_keys == Some(OsStr::new("1")) && disposable {
            return Ok(Self {
                class: Class::File,
                place: Place::File(file_directory(&root)),
                home,
            });
        }
        Ok(Self {
            class: platform::class(),
            place: Place::System,
            home,
        })
    }

    /// What this keystore declares in a device certificate.
    pub fn class(&self) -> Class {
        self.class
    }

    /// Keeps the seed of `key`. A new key always makes a new item: an item
    /// that is already there keeps the access its maker gave it, so a program
    /// that made one first could read a key written into it.
    pub(super) fn add(&self, key: &PublicKey, seed: &[u8]) -> Result<(), KeystoreError> {
        let name = self.name(key);
        match &self.place {
            Place::System => platform::add(&name, seed),
            Place::File(directory) => file::add(directory, &name, seed),
        }
    }

    pub(super) fn read(&self, key: &PublicKey) -> Result<Zeroizing<Vec<u8>>, KeystoreError> {
        let name = self.name(key);
        match &self.place {
            Place::System => system::read(&name),
            Place::File(directory) => file::read(directory, &name),
        }
        .map(Zeroizing::new)
    }

    /// Forgets the private half of `key`. One that is already gone is
    /// forgotten.
    pub fn remove(&self, key: &PublicKey) -> Result<(), KeystoreError> {
        let name = self.name(key);
        let removed = match &self.place {
            Place::System => system::remove(&name),
            Place::File(directory) => file::remove(directory, &name),
        };
        match removed {
            Err(KeystoreError::Missing) => Ok(()),
            result => result,
        }
    }

    fn name(&self, key: &PublicKey) -> String {
        format!("{}.{key}", self.home)
    }
}

/// The first 16 bytes of a hash of the app home's real path, in hex. A copy
/// of a home in another place has another tag, so it finds none of the
/// original's keys.
fn home_tag(root: &Path) -> String {
    let digest = Sha256::new()
        .chain_update(b"dure-team-keystore-home:1\0")
        .chain_update(root.as_os_str().as_encoded_bytes())
        .finalize();
    digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether two paths name one directory. The account's root may not exist
/// yet, and then only its spelling can match.
fn same_place(root: &Path, account: &Path) -> bool {
    std::fs::canonicalize(account).map_or(root == account, |account| root == account)
}

/// The system's credential store, through `keyring`.
mod system {
    use super::KeystoreError;

    pub(super) fn entry(name: &str) -> Result<keyring::Entry, KeystoreError> {
        keyring::Entry::new(super::SERVICE, name).map_err(refusal)
    }

    pub(super) fn read(name: &str) -> Result<Vec<u8>, KeystoreError> {
        entry(name)?.get_secret().map_err(refusal)
    }

    pub(super) fn remove(name: &str) -> Result<(), KeystoreError> {
        entry(name)?.delete_credential().map_err(refusal)
    }

    pub(super) fn refusal(error: keyring::Error) -> KeystoreError {
        match error {
            keyring::Error::NoEntry => KeystoreError::Missing,
            _ => KeystoreError::Unavailable,
        }
    }
}

/// Keys as files in a disposable root, readable by this account only.
mod file {
    use std::fs::OpenOptions;
    use std::io::{ErrorKind, Read, Write};
    use std::path::Path;

    use super::KeystoreError;

    fn options() -> OpenOptions {
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        options
    }

    fn refusal(error: std::io::Error) -> KeystoreError {
        match error.kind() {
            ErrorKind::AlreadyExists => KeystoreError::Exists,
            ErrorKind::NotFound => KeystoreError::Missing,
            _ => KeystoreError::Unavailable,
        }
    }

    pub(super) fn add(directory: &Path, name: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(directory).map_err(refusal)?;
        let mut file = options()
            .write(true)
            .create_new(true)
            .open(directory.join(name))
            .map_err(refusal)?;
        file.write_all(secret)
            .and_then(|()| file.sync_all())
            .map_err(refusal)
    }

    pub(super) fn read(directory: &Path, name: &str) -> Result<Vec<u8>, KeystoreError> {
        let mut secret = Vec::new();
        options()
            .read(true)
            .open(directory.join(name))
            .and_then(|mut file| file.read_to_end(&mut secret))
            .map_err(refusal)?;
        Ok(secret)
    }

    pub(super) fn remove(directory: &Path, name: &str) -> Result<(), KeystoreError> {
        std::fs::remove_file(directory.join(name)).map_err(refusal)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement};
    use security_framework::os::macos::keychain::SecKeychain;

    use super::{Class, KeystoreError, SERVICE};

    const DUPLICATE_ITEM: i32 = -25299;

    /// A release: Developer ID, this team, this app. An item's access list
    /// names the signature of the build that made it, so a build anybody can
    /// make again protects nothing.
    const RELEASE: &str = concat!(
        "identifier \"io.hebbian.ade\" and anchor apple generic",
        " and certificate 1[field.1.2.840.113635.100.6.2.6]",
        " and certificate leaf[field.1.2.840.113635.100.6.1.13]",
        " and certificate leaf[subject.OU] = \"8L5WFHS4F9\"",
    );

    /// `keyring` updates an item it finds. This only ever adds one.
    pub(super) fn add(name: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        SecKeychain::default()
            .and_then(|keychain| keychain.add_generic_password(SERVICE, name, secret))
            .map_err(|error| match error.code() {
                DUPLICATE_ITEM => KeystoreError::Exists,
                _ => KeystoreError::Unavailable,
            })
    }

    pub(super) fn class() -> Class {
        if satisfies(RELEASE) {
            Class::OsBound
        } else {
            Class::OsUnbound
        }
    }

    fn satisfies(requirement: &str) -> bool {
        let Ok(requirement) = requirement.parse::<SecRequirement>() else {
            return false;
        };
        SecCode::for_self(Flags::NONE)
            .and_then(|code| code.check_validity(Flags::NONE, &requirement))
            .is_ok()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_test_build_is_not_bound() {
            assert!(RELEASE.parse::<SecRequirement>().is_ok());
            assert_eq!(class(), Class::OsUnbound);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::system::{entry, read, refusal};
    use super::{Class, KeystoreError};

    /// These stores have no call that only adds. Nothing here binds a key to
    /// the app either, so looking first is as much as there is. Names are
    /// made from keys nobody has seen yet, so no other writer races for one.
    pub(super) fn add(name: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        match read(name) {
            Err(KeystoreError::Missing) => entry(name)?.set_secret(secret).map_err(refusal),
            Ok(_) => Err(KeystoreError::Exists),
            Err(error) => Err(error),
        }
    }

    pub(super) fn class() -> Class {
        Class::OsUnbound
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(byte: u8) -> PublicKey {
        PublicKey::new([byte; 32])
    }

    /// An app root and an account root beside it, as a QA runner makes them.
    fn roots() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temporary = tempfile::tempdir().unwrap();
        let qa = temporary.path().join("qa/.dure");
        let account = temporary.path().join("account/.dure");
        std::fs::create_dir_all(&qa).unwrap();
        std::fs::create_dir_all(&account).unwrap();
        (temporary, qa, account)
    }

    fn qa(root: &Path, account: &Path) -> Keystore {
        Keystore::choose(root, Some(OsStr::new("1")), Some(account)).unwrap()
    }

    #[test]
    fn each_class_has_the_contract_s_name() {
        for (class, name) in [
            (Class::OsBound, "os_bound"),
            (Class::OsUnbound, "os_unbound"),
            (Class::File, "file"),
        ] {
            assert_eq!(class.name().as_str(), name);
            assert_eq!(Class::named(&class.name()), Some(class));
        }
        let unknown = KeystoreClass::new("tpm_bound").unwrap();
        assert_eq!(Class::named(&unknown), None);
    }

    #[test]
    fn only_the_flag_in_a_disposable_root_picks_the_file_store() {
        let (_temporary, qa_root, account) = roots();
        assert_eq!(qa(&qa_root, &account).class(), Class::File);

        let system = platform::class();
        for (root, flag, account) in [
            // The person's own root, whatever the environment says.
            (&account, Some("1"), Some(account.as_path())),
            // No flag, or another value.
            (&qa_root, None, Some(account.as_path())),
            (&qa_root, Some("true"), Some(account.as_path())),
            (&qa_root, Some(""), Some(account.as_path())),
            // An account whose root can't be told.
            (&qa_root, Some("1"), None),
        ] {
            let chosen = Keystore::choose(root, flag.map(OsStr::new), account).unwrap();
            assert_eq!(chosen.class(), system, "{root:?} {flag:?} {account:?}");
            assert!(matches!(chosen.place, Place::System));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_person_s_root_is_the_person_s_root() {
        let (temporary, _qa_root, account) = roots();
        let link = temporary.path().join("link");
        std::os::unix::fs::symlink(&account, &link).unwrap();
        let chosen = Keystore::choose(&link, Some(OsStr::new("1")), Some(&account)).unwrap();
        assert_ne!(chosen.class(), Class::File);
    }

    #[test]
    fn a_root_that_does_not_exist_has_no_keystore() {
        let (temporary, _qa_root, account) = roots();
        let missing = temporary.path().join("missing");
        let chosen = Keystore::choose(&missing, Some(OsStr::new("1")), Some(&account));
        assert_eq!(chosen.unwrap_err(), KeystoreError::Unavailable);
    }

    #[test]
    fn the_file_store_adds_and_never_writes_over() {
        let (_temporary, root, account) = roots();
        let store = qa(&root, &account);
        assert_eq!(store.read(&key(1)).unwrap_err(), KeystoreError::Missing);
        store.add(&key(1), b"first").unwrap();
        assert_eq!(store.add(&key(1), b"second"), Err(KeystoreError::Exists));
        assert_eq!(store.read(&key(1)).unwrap().as_slice(), b"first");
        store.remove(&key(1)).unwrap();
        store.remove(&key(1)).unwrap();
        assert_eq!(store.read(&key(1)).unwrap_err(), KeystoreError::Missing);
    }

    #[cfg(unix)]
    #[test]
    fn the_file_store_is_this_account_s_alone() {
        use std::os::unix::fs::PermissionsExt;

        let (_temporary, root, account) = roots();
        let store = qa(&root, &account);
        store.add(&key(2), b"seed").unwrap();
        let directory = file_directory(&root);
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&directory), 0o700);
        assert_eq!(mode(&directory.join(store.name(&key(2)))), 0o600);

        // A planted link is not followed, for reading or writing.
        let elsewhere = root.join("elsewhere");
        std::fs::write(&elsewhere, b"planted").unwrap();
        std::os::unix::fs::symlink(&elsewhere, directory.join(store.name(&key(3)))).unwrap();
        assert_eq!(store.read(&key(3)).unwrap_err(), KeystoreError::Unavailable);
        assert_eq!(store.add(&key(3), b"seed"), Err(KeystoreError::Exists));
        assert_eq!(std::fs::read(&elsewhere).unwrap(), b"planted");
    }

    #[test]
    fn two_homes_never_name_one_key_alike() {
        let (temporary, root, account) = roots();
        let other = temporary.path().join("other/.dure");
        std::fs::create_dir_all(&other).unwrap();
        let (first, second) = (qa(&root, &account), qa(&other, &account));
        assert_ne!(first.name(&key(4)), second.name(&key(4)));

        // The system's store is one place for every home: only the name
        // keeps another home, or a copy of this one, from finding a key.
        first.add(&key(4), b"seed").unwrap();
        let other_home_same_place = Keystore {
            home: second.home.clone(),
            ..first.clone()
        };
        assert_eq!(
            other_home_same_place.read(&key(4)).unwrap_err(),
            KeystoreError::Missing
        );
    }

    #[test]
    fn a_name_is_the_home_and_the_whole_key() {
        let (_temporary, root, account) = roots();
        let store = qa(&root, &account);
        let name = store.name(&key(0xab));
        let (home, key_text) = name.split_once('.').unwrap();
        assert_eq!(home.len(), 32);
        assert!(home.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(key_text, "ab".repeat(32));
        // The same home, however it is spelled, has one tag.
        let spelled = root.join("..").join(".dure");
        assert_eq!(qa(&spelled, &account).name(&key(0xab)), name);
    }
}
