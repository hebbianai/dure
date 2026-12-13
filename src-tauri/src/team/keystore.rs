//! Where this device keeps the private keys of its team organizations.
//!
//! The system's credential store holds them, except in a disposable test
//! root, where a plain file does. How much either protects depends on the
//! build, and the keystore class says it: the class is signed into each
//! device certificate, so the host and every member can see it (contract D0,
//! section 2).
//!
//! On macOS a build the system binds keys to keeps them in the
//! data-protection keychain, in the app's own access group, when the running
//! app holds that group: a release signed with this team's provisioning
//! profile (#1441). Another program of the same user can't read, plant or
//! delete an item there, and replacing a keychain file changes nothing. Items
//! never sync and never leave this Mac, by backup or migration.
//!
//! A release that doesn't hold the group, signed before the profile existed
//! or with the release switch off, keeps them as before: in the account's
//! login keychain, opened by its path. The default keychain is the person's
//! to choose, and so any program of theirs can point it at a keychain it
//! made. The two keychains share no items, so a workspace made under one
//! doesn't open under the other.
//!
//! A key is kept under a name made of this app home and the key's own public
//! half. Two app homes on one account never look up each other's keys, and a
//! key can't be confused with another one, because nobody else can make the
//! name of a key before it exists. The home is named by its real path, so a
//! home opened through another spelling of it, such as a macOS firmlink,
//! finds none of its keys: it fails closed.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

use dure_team::id::KeystoreClass;
use dure_team::identity::PublicKey;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const SERVICE: &str = "io.hebbian.ade.team";

/// The app's keychain access group: its App ID, which the release's
/// entitlements grant (`src-tauri/macos-release.entitlements`). A test holds
/// the two equal.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const ACCESS_GROUP: &str = "8L5WFHS4F9.io.hebbian.ade";

/// The variable that lets a development build keep keys in a file, and only
/// in a root that is not the person's own (contract D0, 2.3).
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

    /// Whether the system asks the person to confirm it's them before what
    /// needs their presence. A test root's plain file has nobody to ask, and
    /// an unbound key cannot count an approval at all.
    pub fn asks(self) -> bool {
        self == Self::OsBound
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

/// What a keystore item holds, which decides its name.
#[derive(Clone, Copy, Debug)]
pub(super) enum Item<'a> {
    /// The seed of a key, named by its public half.
    Key(&'a PublicKey),
    /// The key and counter that seal one record at one generation
    /// (`seal.rs`). Each generation is a new item.
    Seal { record: &'a str, generation: u64 },
}

/// What the running build may use: decided when it was compiled, and by its
/// signature.
#[derive(Clone, Debug)]
pub(super) struct Build {
    /// A development build. Only one may keep keys in a file: in a release
    /// the variable would be one more way for another program to move a
    /// person's new keys out of the system's store.
    pub(super) debug: bool,
    /// The class of the system's store for this build.
    pub(super) system: Class,
    /// Whether the running app holds the app's keychain access group, read
    /// from the entitlements the system checked when it started the app.
    /// Only a release signed with this team's provisioning profile does
    /// (#1441).
    pub(super) entitled: bool,
    /// The account's login keychain on macOS: where a build the system binds
    /// keys to keeps them while it isn't entitled, and where an entitled one
    /// looks for what the internal trial left. `None` when it can't be found,
    /// and then nothing is kept or looked for there.
    pub(super) bound_keychain: Option<PathBuf>,
}

impl Build {
    fn this() -> Self {
        Self {
            debug: cfg!(debug_assertions),
            system: platform::class(),
            entitled: platform::holds_access_group(),
            bound_keychain: crate::app_home::account_home().map(|home| {
                home.join("Library")
                    .join("Keychains")
                    .join("login.keychain-db")
            }),
        }
    }
}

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
    System(platform::Store),
    File(PathBuf),
}

impl Keystore {
    /// The keystore of the app home at `app_root`, as this process was
    /// started: in a development build, `DURE_TEAM_QA_KEYS=1` picks the file
    /// store, but only where the root is not the one this account has by
    /// default.
    pub fn for_app_root(app_root: &Path) -> Result<Self, KeystoreError> {
        Self::choose(
            app_root,
            std::env::var_os(QA_KEYS_VARIABLE).as_deref(),
            crate::app_home::account_app_root().as_deref(),
            Build::this(),
        )
    }

    pub(super) fn choose(
        app_root: &Path,
        qa_keys: Option<&OsStr>,
        account_root: Option<&Path>,
        build: Build,
    ) -> Result<Self, KeystoreError> {
        let root = std::fs::canonicalize(app_root).map_err(|_| KeystoreError::Unavailable)?;
        let home = home_tag(&root);
        // An account whose root can't be found has no disposable roots: the
        // flag then changes nothing. A build the system binds keys to never
        // gives that up.
        let file = build.debug
            && build.system != Class::OsBound
            && qa_keys == Some(OsStr::new("1"))
            && account_root.is_some_and(|account| is_elsewhere(&root, account));
        if file {
            return Ok(Self {
                class: Class::File,
                place: Place::File(file_directory(&root)),
                home,
            });
        }
        Ok(Self {
            class: build.system,
            place: Place::System(platform::Store::new(
                build.system,
                build.entitled,
                build.bound_keychain,
            )),
            home,
        })
    }

    /// What this keystore declares in a device certificate.
    pub fn class(&self) -> Class {
        self.class
    }

    /// Whether it keeps items in the data-protection keychain. Both keychains
    /// have the class `os_bound`, and neither holds the other's seals, so
    /// their records are kept apart (`record.rs`).
    pub(super) fn protected(&self) -> bool {
        match &self.place {
            Place::System(store) => store.protected(),
            Place::File(_) => false,
        }
    }

    /// Keeps a new item. It always makes one: an item that is already there
    /// keeps the access its maker gave it, so a program that made one first
    /// could read a secret written into it.
    pub(super) fn add(&self, item: Item<'_>, secret: &[u8]) -> Result<(), KeystoreError> {
        let name = self.name(item);
        match &self.place {
            Place::System(store) => store.add(&name, secret),
            Place::File(directory) => file::add(directory, &name, secret),
        }
    }

    pub(super) fn read(&self, item: Item<'_>) -> Result<Zeroizing<Vec<u8>>, KeystoreError> {
        let name = self.name(item);
        match &self.place {
            Place::System(store) => store.read(&name),
            Place::File(directory) => file::read(directory, &name),
        }
        .map(Zeroizing::new)
    }

    /// Deletes an item that is there: one that is not is `Missing`.
    pub(super) fn delete(&self, item: Item<'_>) -> Result<(), KeystoreError> {
        let name = self.name(item);
        match &self.place {
            Place::System(store) => store.delete(&name),
            Place::File(directory) => file::remove(directory, &name),
        }
    }

    /// Deletes an item. One that is already gone is deleted.
    pub(super) fn remove(&self, item: Item<'_>) -> Result<(), KeystoreError> {
        match self.delete(item) {
            Err(KeystoreError::Missing) => Ok(()),
            result => result,
        }
    }

    /// Every seal this app home holds, as (record, generation), read from
    /// their names only. `None` from a store that can't list them.
    pub(super) fn seals(&self) -> Result<Option<Vec<(String, u64)>>, KeystoreError> {
        let prefix = format!("{}.seal.", self.home);
        let names = match &self.place {
            Place::System(store) => store.names(&prefix)?,
            Place::File(directory) => Some(file::names(directory, &prefix)?),
        };
        Ok(names.map(|names| {
            names
                .iter()
                .filter_map(|name| {
                    let (record, generation) = name.strip_prefix(&prefix)?.rsplit_once('.')?;
                    Some((record.to_string(), generation.parse().ok()?))
                })
                .collect()
        }))
    }

    fn name(&self, item: Item<'_>) -> String {
        match item {
            Item::Key(key) => format!("{}.{key}", self.home),
            Item::Seal { record, generation } => {
                format!("{}.seal.{record}.{generation}", self.home)
            }
        }
    }
}

/// What became of the items an earlier build left in the login keychain.
#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct Leftovers {
    /// The account's login keychain, where they were looked for.
    pub(super) keychain: PathBuf,
    /// How many were deleted.
    pub(super) deleted: usize,
    /// The names of those the keychain kept: items whose access list doesn't
    /// trust this build, which it may not delete without asking the person,
    /// such as ones a development build made.
    pub(super) kept: Vec<String>,
}

/// Deletes the items a build before the data-protection keychain kept for
/// the app home at `app_root` in the account's login keychain, by name and
/// never read (#1441). Nothing moves from there to the protected keychain
/// (ruled on #1682). Only a release that keeps keys in the protected
/// keychain looks: one that isn't entitled still keeps them in the login
/// keychain, and a test or development build never opens the person's login
/// keychain for this, whatever its `HOME`. `None` from a build that doesn't
/// look.
pub(super) fn delete_login_keychain_leftovers(
    app_root: &Path,
) -> Result<Option<Leftovers>, KeystoreError> {
    #[cfg(target_os = "macos")]
    {
        leftovers_in(app_root, &Build::this(), platform::delete_leftovers)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app_root;
        Ok(None)
    }
}

/// [`delete_login_keychain_leftovers`] for `build`, with the deleter given,
/// so a test can show that only a bound, entitled build looks.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn leftovers_in(
    app_root: &Path,
    build: &Build,
    delete: impl FnOnce(&Path, &str) -> Result<Leftovers, KeystoreError>,
) -> Result<Option<Leftovers>, KeystoreError> {
    if build.system != Class::OsBound || !build.entitled {
        return Ok(None);
    }
    let root = std::fs::canonicalize(app_root).map_err(|_| KeystoreError::Unavailable)?;
    let login = build
        .bound_keychain
        .as_deref()
        .ok_or(KeystoreError::Unavailable)?;
    delete(login, &format!("{}.", home_tag(&root))).map(Some)
}

/// A disposable QA root and its file store, for the tests of every module
/// that keeps something in a keystore.
#[cfg(test)]
pub(super) fn test_file_store() -> (tempfile::TempDir, Keystore) {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("qa/.dure");
    std::fs::create_dir_all(&root).unwrap();
    let account = temporary.path().join("account/.dure");
    let build = Build {
        debug: true,
        system: Class::OsUnbound,
        entitled: false,
        bound_keychain: None,
    };
    let keystore = Keystore::choose(&root, Some(OsStr::new("1")), Some(&account), build).unwrap();
    assert_eq!(keystore.class(), Class::File);
    (temporary, keystore)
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

/// Whether `root` is surely not the account's own root. The directories are
/// compared themselves, not their paths: a path can reach the person's root
/// by a link, by letters in another case or by a firmlink such as
/// `/System/Volumes/Data/Users`. An account root that does not exist is
/// elsewhere, since `root` does; any other doubt, about either, is not.
fn is_elsewhere(root: &Path, account: &Path) -> bool {
    match std::fs::metadata(account) {
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        Ok(_) => matches!(same_file::is_same_file(root, account), Ok(false)),
    }
}

/// Keys as files in a disposable root. On Unix only this account can read
/// them; on Windows they are as private as the root's folder.
mod file {
    use std::fs::OpenOptions;
    use std::io::{ErrorKind, Read, Write};
    use std::path::Path;

    use super::KeystoreError;

    #[cfg(unix)]
    fn options() -> OpenOptions {
        use std::os::unix::fs::OpenOptionsExt;
        let mut options = OpenOptions::new();
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        options
    }

    #[cfg(not(unix))]
    fn options() -> OpenOptions {
        OpenOptions::new()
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

    /// A seed or a seal is a few dozen bytes of a regular file.
    pub(super) fn read(directory: &Path, name: &str) -> Result<Vec<u8>, KeystoreError> {
        const MAX_SECRET_BYTES: u64 = 1024;
        let file = options()
            .read(true)
            .open(directory.join(name))
            .map_err(refusal)?;
        let metadata = file.metadata().map_err(refusal)?;
        if !metadata.is_file() || metadata.len() > MAX_SECRET_BYTES {
            return Err(KeystoreError::Unavailable);
        }
        let mut secret = Vec::new();
        file.take(MAX_SECRET_BYTES)
            .read_to_end(&mut secret)
            .map_err(refusal)?;
        Ok(secret)
    }

    pub(super) fn remove(directory: &Path, name: &str) -> Result<(), KeystoreError> {
        std::fs::remove_file(directory.join(name)).map_err(refusal)
    }

    pub(super) fn names(directory: &Path, prefix: &str) -> Result<Vec<String>, KeystoreError> {
        let entries = match std::fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(refusal(error)),
        };
        let mut names = Vec::new();
        for entry in entries {
            let name = entry.map_err(refusal)?.file_name();
            if let Some(name) = name.to_str().filter(|name| name.starts_with(prefix)) {
                names.push(name.to_string());
            }
        }
        Ok(names)
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::{Path, PathBuf};

    use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
    use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement};
    use security_framework::os::macos::keychain::SecKeychain;

    use super::{Class, KeystoreError, ACCESS_GROUP, SERVICE};

    const DUPLICATE_ITEM: i32 = -25299;
    const ITEM_NOT_FOUND: i32 = -25300;

    /// A release: Developer ID, this team, this app. In the login keychain an
    /// item's access list names the signature of the build that made it, so
    /// a build anybody can make again protects nothing. In the
    /// data-protection keychain only a build holding the app's access group
    /// reaches the items, and the profile that grants the group names this
    /// team's certificates.
    const RELEASE: &str = concat!(
        "identifier \"io.hebbian.ade\" and anchor apple generic",
        " and certificate 1[field.1.2.840.113635.100.6.2.6]",
        " and certificate leaf[field.1.2.840.113635.100.6.1.13]",
        " and certificate leaf[subject.OU] = \"8L5WFHS4F9\"",
    );

    /// The keychain this build keeps its items in.
    #[derive(Clone, Debug)]
    pub(in super::super) enum Store {
        /// The default keychain, for a build nothing binds keys to: a
        /// disposable `HOME` brings its own.
        Default,
        /// The account's login keychain, by path, for a release that doesn't
        /// hold the app's access group. Every call names it, so none follows
        /// a default another program set. `None`: it was not found, and
        /// nothing is kept.
        Login(Option<PathBuf>),
        /// The data-protection keychain, in the app's access group, for a
        /// release that holds the group. A build without it is refused every
        /// call there.
        Protected,
    }

    impl Store {
        pub(in super::super) fn new(
            class: Class,
            entitled: bool,
            bound_keychain: Option<PathBuf>,
        ) -> Self {
            match class {
                Class::OsBound if entitled => Self::Protected,
                Class::OsBound => Self::Login(bound_keychain),
                Class::OsUnbound | Class::File => Self::Default,
            }
        }

        pub(in super::super) fn protected(&self) -> bool {
            matches!(self, Self::Protected)
        }

        /// The keychain file a `Default` or `Login` store keeps its items in.
        fn keychain(&self) -> Result<SecKeychain, KeystoreError> {
            match self {
                Self::Default => SecKeychain::default(),
                // Opening a path that holds no keychain succeeds, and every
                // search in it then finds nothing.
                Self::Login(Some(path)) if path.is_file() => SecKeychain::open(path),
                Self::Login(_) | Self::Protected => return Err(KeystoreError::Unavailable),
            }
            .map_err(|_| KeystoreError::Unavailable)
        }

        /// `keyring` updates an item it finds. This only ever adds one.
        pub(in super::super) fn add(&self, name: &str, secret: &[u8]) -> Result<(), KeystoreError> {
            match self {
                Self::Protected => protected::add(name, secret),
                Self::Default | Self::Login(_) => self
                    .keychain()?
                    .add_generic_password(SERVICE, name, secret)
                    .map_err(|error| match error.code() {
                        DUPLICATE_ITEM => KeystoreError::Exists,
                        _ => KeystoreError::Unavailable,
                    }),
            }
        }

        pub(in super::super) fn read(&self, name: &str) -> Result<Vec<u8>, KeystoreError> {
            match self {
                Self::Protected => protected::read(name),
                Self::Default | Self::Login(_) => {
                    match self.keychain()?.find_generic_password(SERVICE, name) {
                        Ok((secret, _item)) => Ok(secret.to_vec()),
                        Err(error) if error.code() == ITEM_NOT_FOUND => Err(KeystoreError::Missing),
                        Err(_) => Err(KeystoreError::Unavailable),
                    }
                }
            }
        }

        /// The system's answer: `keyring` drops the status of the delete it
        /// makes.
        pub(in super::super) fn delete(&self, name: &str) -> Result<(), KeystoreError> {
            match self {
                Self::Protected => protected::delete(name),
                Self::Default | Self::Login(_) => delete_in(&self.keychain()?, name),
            }
        }

        /// The names of this service's items that begin with `prefix`. Only
        /// their attributes are read.
        pub(in super::super) fn names(
            &self,
            prefix: &str,
        ) -> Result<Option<Vec<String>>, KeystoreError> {
            match self {
                Self::Protected => protected::names(prefix).map(Some),
                Self::Default | Self::Login(_) => names_in(&self.keychain()?, prefix).map(Some),
            }
        }
    }

    /// Deletes this service's item `name` from a file-based keychain.
    fn delete_in(keychain: &SecKeychain, name: &str) -> Result<(), KeystoreError> {
        ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .keychains(std::slice::from_ref(keychain))
            .service(SERVICE)
            .account(name)
            .delete()
            .map_err(|error| match error.code() {
                ITEM_NOT_FOUND => KeystoreError::Missing,
                _ => KeystoreError::Unavailable,
            })
    }

    /// The names of this service's items in a file-based keychain that begin
    /// with `prefix`, from their attributes, which no access list guards.
    fn names_in(keychain: &SecKeychain, prefix: &str) -> Result<Vec<String>, KeystoreError> {
        let found = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .keychains(std::slice::from_ref(keychain))
            .service(SERVICE)
            .load_attributes(true)
            .limit(Limit::All)
            .search();
        let items = match found {
            Ok(items) => items,
            Err(error) if error.code() == ITEM_NOT_FOUND => Vec::new(),
            Err(_) => return Err(KeystoreError::Unavailable),
        };
        Ok(items
            .iter()
            .filter_map(|item| item.simplify_dict()?.remove("acct"))
            .filter(|name| name.starts_with(prefix))
            .collect())
    }

    /// Deletes this service's items whose names begin with `prefix` from the
    /// keychain file at `login`, without reading one (#1441): what a build
    /// before the data-protection keychain kept there. It never asks the
    /// person: an item whose access list doesn't trust this build is kept and
    /// named, and the rest go on. A file that isn't there holds none.
    pub(super) fn delete_leftovers(
        login: &Path,
        prefix: &str,
    ) -> Result<super::Leftovers, KeystoreError> {
        let mut leftovers = super::Leftovers {
            keychain: login.to_path_buf(),
            ..Default::default()
        };
        if !login.is_file() {
            return Ok(leftovers);
        }
        let keychain = SecKeychain::open(login).map_err(|_| KeystoreError::Unavailable)?;
        // Listing reads attributes only, which never asks.
        let names = names_in(&keychain, prefix)?;
        if names.is_empty() {
            return Ok(leftovers);
        }
        // Process-wide while it lasts: only on a Mac that had the trial, once,
        // and only while there is something to delete.
        let _quiet =
            SecKeychain::disable_user_interaction().map_err(|_| KeystoreError::Unavailable)?;
        for name in names {
            match delete_in(&keychain, &name) {
                Ok(()) => leftovers.deleted += 1,
                Err(KeystoreError::Missing) => {}
                Err(_) => leftovers.kept.push(name),
            }
        }
        Ok(leftovers)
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

    /// Whether the running app holds the app's keychain access group. The
    /// system stops a release at launch that claims the group without a
    /// profile granting it, so a running app that claims it holds it. A
    /// release signed without the profile, or with the switch off, doesn't
    /// claim it, and keeps today's login keychain.
    pub(super) fn holds_access_group() -> bool {
        entitlement::access_groups()
            .iter()
            .any(|group| group == ACCESS_GROUP)
    }

    /// The running process's own entitlements, as the system checked them.
    mod entitlement {
        use std::ffi::c_void;
        use std::ptr;

        use core_foundation::array::{CFArray, CFArrayRef};
        use core_foundation::base::{CFType, CFTypeRef, TCFType};
        use core_foundation::string::{CFString, CFStringRef};

        #[link(name = "Security", kind = "framework")]
        extern "C" {
            // Neither Security crate declares these.
            fn SecTaskCreateFromSelf(allocator: *const c_void) -> CFTypeRef;
            fn SecTaskCopyValueForEntitlement(
                task: CFTypeRef,
                entitlement: CFStringRef,
                error: *mut *const c_void,
            ) -> CFTypeRef;
        }

        /// The groups the `keychain-access-groups` entitlement names: none
        /// when the process has none, or it isn't a list.
        pub(super) fn access_groups() -> Vec<String> {
            // Both calls hand over what they return.
            let task = unsafe { SecTaskCreateFromSelf(ptr::null()) };
            if task.is_null() {
                return Vec::new();
            }
            let task = unsafe { CFType::wrap_under_create_rule(task) };
            let entitlement = CFString::new("keychain-access-groups");
            let value = unsafe {
                SecTaskCopyValueForEntitlement(
                    task.as_CFTypeRef(),
                    entitlement.as_concrete_TypeRef(),
                    ptr::null_mut(),
                )
            };
            if value.is_null() {
                return Vec::new();
            }
            let value = unsafe { CFType::wrap_under_create_rule(value) };
            if !value.instance_of::<CFArray>() {
                return Vec::new();
            }
            // An array, checked above.
            let groups: CFArray<CFType> =
                unsafe { CFArray::wrap_under_get_rule(value.as_CFTypeRef() as CFArrayRef) };
            groups
                .iter()
                .filter_map(|group| group.downcast::<CFString>())
                .map(|group| group.to_string())
                .collect()
        }
    }

    /// The data-protection keychain, through the raw item calls: each one
    /// names every attribute here, so none depends on a default or a
    /// feature of the safe wrapper.
    mod protected {
        use std::ptr;

        use core_foundation::array::{CFArray, CFArrayRef};
        use core_foundation::base::{CFType, CFTypeRef, TCFType};
        use core_foundation::boolean::CFBoolean;
        use core_foundation::data::CFData;
        use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
        use core_foundation::string::{CFString, CFStringRef};
        use security_framework_sys::access_control::kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly;
        use security_framework_sys::item::{
            kSecAttrAccessGroup, kSecAttrAccount, kSecAttrService, kSecAttrSynchronizable,
            kSecClass, kSecClassGenericPassword, kSecMatchLimit, kSecMatchLimitAll,
            kSecReturnAttributes, kSecReturnData, kSecUseDataProtectionKeychain, kSecValueData,
        };
        use security_framework_sys::keychain_item::{
            SecItemAdd, SecItemCopyMatching, SecItemDelete,
        };

        use super::super::{KeystoreError, ACCESS_GROUP, SERVICE};
        use super::{DUPLICATE_ITEM, ITEM_NOT_FOUND};

        type Query = Vec<(CFString, CFType)>;

        #[link(name = "Security", kind = "framework")]
        extern "C" {
            /// The accessibility attribute, which the -sys crate doesn't
            /// declare.
            static kSecAttrAccessible: CFStringRef;
        }

        fn key(constant: CFStringRef) -> CFString {
            // The system's constant strings live as long as the process.
            unsafe { CFString::wrap_under_get_rule(constant) }
        }

        /// What every call names: this service's items in the app's access
        /// group of the data-protection keychain, and never one that syncs.
        pub(super) fn query(account: Option<&str>) -> Query {
            let mut query = unsafe {
                vec![
                    (key(kSecClass), key(kSecClassGenericPassword).into_CFType()),
                    (key(kSecAttrService), CFString::new(SERVICE).into_CFType()),
                    (
                        key(kSecUseDataProtectionKeychain),
                        CFBoolean::true_value().into_CFType(),
                    ),
                    (
                        key(kSecAttrAccessGroup),
                        CFString::new(ACCESS_GROUP).into_CFType(),
                    ),
                    (
                        key(kSecAttrSynchronizable),
                        CFBoolean::false_value().into_CFType(),
                    ),
                ]
            };
            if let Some(account) = account {
                let name = unsafe { key(kSecAttrAccount) };
                query.push((name, CFString::new(account).into_CFType()));
            }
            query
        }

        /// A new item: readable from the first unlock after a start, also
        /// while the screen is locked, since agents work then, and only on
        /// this Mac, so never in a backup another Mac restores.
        pub(super) fn add_attributes(name: &str, secret: &[u8]) -> Query {
            let mut attributes = query(Some(name));
            unsafe {
                attributes.push((
                    key(kSecValueData),
                    CFData::from_buffer(secret).into_CFType(),
                ));
                attributes.push((
                    key(kSecAttrAccessible),
                    key(kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly).into_CFType(),
                ));
            }
            attributes
        }

        pub(super) fn add(name: &str, secret: &[u8]) -> Result<(), KeystoreError> {
            let attributes = CFDictionary::from_CFType_pairs(&add_attributes(name, secret));
            match unsafe { SecItemAdd(attributes.as_concrete_TypeRef(), ptr::null_mut()) } {
                0 => Ok(()),
                DUPLICATE_ITEM => Err(KeystoreError::Exists),
                _ => Err(KeystoreError::Unavailable),
            }
        }

        /// What `SecItemCopyMatching` gives, owned. `Missing` when nothing
        /// matches.
        fn copy_matching(query: Query) -> Result<CFType, KeystoreError> {
            let query = CFDictionary::from_CFType_pairs(&query);
            let mut found: CFTypeRef = ptr::null();
            match unsafe { SecItemCopyMatching(query.as_concrete_TypeRef(), &mut found) } {
                // The call hands over its result.
                0 if !found.is_null() => Ok(unsafe { CFType::wrap_under_create_rule(found) }),
                ITEM_NOT_FOUND => Err(KeystoreError::Missing),
                _ => Err(KeystoreError::Unavailable),
            }
        }

        pub(super) fn read(name: &str) -> Result<Vec<u8>, KeystoreError> {
            let mut query = query(Some(name));
            query.push((
                unsafe { key(kSecReturnData) },
                CFBoolean::true_value().into_CFType(),
            ));
            let secret = copy_matching(query)?
                .downcast::<CFData>()
                .ok_or(KeystoreError::Unavailable)?;
            Ok(secret.bytes().to_vec())
        }

        pub(super) fn delete(name: &str) -> Result<(), KeystoreError> {
            let query = CFDictionary::from_CFType_pairs(&query(Some(name)));
            match unsafe { SecItemDelete(query.as_concrete_TypeRef()) } {
                0 => Ok(()),
                ITEM_NOT_FOUND => Err(KeystoreError::Missing),
                _ => Err(KeystoreError::Unavailable),
            }
        }

        pub(super) fn names(prefix: &str) -> Result<Vec<String>, KeystoreError> {
            let mut query = query(None);
            unsafe {
                query.push((
                    key(kSecReturnAttributes),
                    CFBoolean::true_value().into_CFType(),
                ));
                query.push((key(kSecMatchLimit), key(kSecMatchLimitAll).into_CFType()));
            }
            let found = match copy_matching(query) {
                Ok(found) => found,
                Err(KeystoreError::Missing) => return Ok(Vec::new()),
                Err(error) => return Err(error),
            };
            if !found.instance_of::<CFArray>() {
                return Err(KeystoreError::Unavailable);
            }
            // An array, checked above, of dictionaries, checked below.
            let items: CFArray<CFType> =
                unsafe { CFArray::wrap_under_get_rule(found.as_CFTypeRef() as CFArrayRef) };
            let account = unsafe { key(kSecAttrAccount) };
            let mut names = Vec::new();
            for item in items.iter() {
                if !item.instance_of::<CFDictionary>() {
                    return Err(KeystoreError::Unavailable);
                }
                let attributes: CFDictionary<CFString, CFType> = unsafe {
                    CFDictionary::wrap_under_get_rule(item.as_CFTypeRef() as CFDictionaryRef)
                };
                if let Some(name) = attributes
                    .find(&account)
                    .and_then(|name| name.downcast::<CFString>())
                    .map(|name| name.to_string())
                    .filter(|name| name.starts_with(prefix))
                {
                    names.push(name);
                }
            }
            Ok(names)
        }
    }

    #[cfg(test)]
    mod tests {
        use std::path::{Path, PathBuf};

        use core_foundation::base::TCFType;
        use core_foundation::boolean::CFBoolean;
        use core_foundation::dictionary::CFDictionary;
        use core_foundation::string::CFString;

        use super::super::ACCESS_GROUP;
        use super::*;

        #[test]
        fn a_test_build_is_not_bound() {
            assert!(RELEASE.parse::<SecRequirement>().is_ok());
            assert_eq!(class(), Class::OsUnbound);
            // Nor does it hold the access group: it claims no entitlement.
            assert!(entitlement::access_groups().is_empty());
            assert!(!holds_access_group());
        }

        /// A release keeps its keys in the protected keychain only while it
        /// holds the app's access group, and in the login keychain, by path,
        /// otherwise. A build nothing binds keys to uses the default one,
        /// entitled or not.
        #[test]
        fn a_release_keeps_keys_where_its_signature_lets_it() {
            let login = PathBuf::from("/Users/someone/Library/Keychains/login.keychain-db");
            assert!(matches!(
                Store::new(Class::OsBound, true, Some(login.clone())),
                Store::Protected
            ));
            assert!(matches!(
                Store::new(Class::OsBound, false, Some(login.clone())),
                Store::Login(Some(path)) if path == login
            ));
            assert!(matches!(
                Store::new(Class::OsBound, false, None),
                Store::Login(None)
            ));
            for class in [Class::OsUnbound, Class::File] {
                for entitled in [false, true] {
                    assert!(matches!(
                        Store::new(class, entitled, Some(login.clone())),
                        Store::Default
                    ));
                }
            }
        }

        #[test]
        fn a_bound_build_without_its_login_keychain_keeps_nothing() {
            let missing = std::env::temp_dir()
                .join("no-such-dir")
                .join("login.keychain-db");
            for store in [Store::Login(None), Store::Login(Some(missing))] {
                assert_eq!(store.read("any").err(), Some(KeystoreError::Unavailable));
                assert_eq!(store.delete("any").err(), Some(KeystoreError::Unavailable));
                assert_eq!(store.names("any").err(), Some(KeystoreError::Unavailable));
                assert_eq!(
                    store.add("any", b"x").err(),
                    Some(KeystoreError::Unavailable)
                );
            }
        }

        /// A test build holds no access group, as a release signed without
        /// the profile doesn't. Were it given the protected store anyway,
        /// the system would refuse it every call, so it keeps nothing and
        /// finds nothing there. Nothing is written: the add is refused too.
        #[test]
        fn a_build_without_the_access_group_keeps_nothing() {
            let store = Store::Protected;
            let name = format!("test.{}.{}", std::process::id(), line!());
            // This calls the system under the person's own `HOME`. First make
            // sure the add names the data-protection keychain and the app's
            // group, so it can't land in the login keychain instead.
            let sent = CFDictionary::from_CFType_pairs(&protected::add_attributes(&name, b"x"));
            let named = |key: &str| sent.find(CFString::new(key)).is_some();
            assert!(named("nleg") && named("agrp"), "the add must name both");
            assert_eq!(store.add(&name, b"x"), Err(KeystoreError::Unavailable));
            assert_eq!(store.read(&name), Err(KeystoreError::Unavailable));
            assert_eq!(store.delete(&name), Err(KeystoreError::Unavailable));
            assert_eq!(store.names("test."), Err(KeystoreError::Unavailable));
        }

        /// What an add names, read back from the dictionary it sends: the
        /// app's group of the data-protection keychain, no sync, and
        /// readable from the first unlock on this Mac only.
        #[test]
        fn a_protected_item_is_the_app_s_and_this_mac_s_alone() {
            let attributes = protected::add_attributes("name", b"seed");
            let sent = CFDictionary::from_CFType_pairs(&attributes);
            let text = |key: &str| {
                sent.find(CFString::new(key))
                    .and_then(|value| value.downcast::<CFString>())
                    .map(|value| value.to_string())
            };
            let flag = |key: &str| {
                sent.find(CFString::new(key))
                    .and_then(|value| value.downcast::<CFBoolean>())
                    .map(bool::from)
            };
            assert_eq!(text("agrp").as_deref(), Some(ACCESS_GROUP));
            assert_eq!(text("svce").as_deref(), Some(SERVICE));
            assert_eq!(text("acct").as_deref(), Some("name"));
            assert_eq!(flag("nleg"), Some(true), "kSecUseDataProtectionKeychain");
            assert_eq!(flag("sync"), Some(false), "kSecAttrSynchronizable");
            // kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly.
            assert_eq!(text("pdmn").as_deref(), Some("cku"));
            // Every other call names the same item the same way.
            assert_eq!(protected::query(Some("name")).len() + 2, attributes.len());
            let _ = sent.as_concrete_TypeRef();
        }

        /// What a trial build left goes by name: only this home's items of
        /// this service, made the way that build made them. One another
        /// program made is kept and named, without a prompt, and the rest go
        /// on. Making a keychain can add it to the search list, so run this
        /// with `--ignored` under a disposable `HOME`, which has its own.
        #[test]
        #[ignore = "makes a keychain, which can join the search list, so it needs a disposable HOME"]
        fn leftovers_are_deleted_by_name_and_only_this_home_s() {
            let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
            let account = crate::app_home::account_home().expect("the account's home");
            assert!(
                matches!(same_file::is_same_file(&home, &account), Ok(false)),
                "run under a disposable HOME, never the person's own"
            );
            let scratch = tempfile::tempdir_in(&home).unwrap();
            let login = scratch.path().join("leftovers.keychain-db");
            let path = login.to_str().unwrap();
            for args in [
                ["create-keychain", "-p", "scratch", path],
                ["unlock-keychain", "-p", "scratch", path],
            ] {
                let made = std::process::Command::new("security").args(args).status();
                assert!(made.unwrap().success(), "{args:?}");
            }
            let _quiet = SecKeychain::disable_user_interaction().unwrap();
            let keychain = SecKeychain::open(&login).unwrap();
            for name in ["home1.key", "home1.seal.0f.1", "home2.key"] {
                keychain
                    .add_generic_password(SERVICE, name, b"seed")
                    .unwrap();
            }
            keychain
                .add_generic_password("another.service", "home1.key", b"x")
                .unwrap();
            // Another program's item, which trusts only that program.
            let planted = std::process::Command::new("security")
                .args(["add-generic-password", "-s", SERVICE, "-a", "home1.planted"])
                .args(["-w", "planted", path])
                .status();
            assert!(planted.unwrap().success());

            let swept = |login: &Path| delete_leftovers(login, "home1.").unwrap();
            let first = swept(&login);
            assert_eq!(first.keychain, login);
            assert_eq!(first.deleted, 2);
            assert_eq!(first.kept, vec!["home1.planted".to_string()]);
            let again = swept(&login);
            assert_eq!(
                (again.deleted, again.kept),
                (0, vec!["home1.planted".to_string()])
            );
            let mut left = names_in(&keychain, "").unwrap();
            left.sort();
            assert_eq!(
                left,
                vec!["home1.planted".to_string(), "home2.key".to_string()]
            );
            assert!(keychain
                .find_generic_password("another.service", "home1.key")
                .is_ok());
            // No file, no leftovers.
            let none = swept(&scratch.path().join("none.keychain-db"));
            assert_eq!((none.deleted, none.kept.len()), (0, 0));
            let deleted = std::process::Command::new("security")
                .args(["delete-keychain", path])
                .status();
            assert!(deleted.unwrap().success());
        }

        /// The system's store, on a keychain that is not the person's. With
        /// `HOME` and `K` in a scratch folder, make `K` the default first:
        /// `security create-keychain -p <pw> K`, then `default-keychain -d
        /// user -s K`, `list-keychains -d user -s K` and `unlock-keychain -p
        /// <pw> K`, each under that `HOME`; then run this with `--ignored`.
        #[test]
        #[ignore = "writes to the default keychain, so it needs a disposable HOME"]
        fn the_keychain_adds_and_never_writes_over() {
            assert_disposable_keychain();
            let _quiet = SecKeychain::disable_user_interaction().unwrap();
            let store = Store::Default;
            let name = format!("test.{}.{}", std::process::id(), line!());
            store.add(&name, b"first").unwrap();
            assert_eq!(store.add(&name, b"second"), Err(KeystoreError::Exists));
            assert_eq!(store.read(&name).unwrap(), b"first");
            assert_eq!(store.names(&name), Ok(Some(vec![name.clone()])));

            // An item another program made first is never written into,
            // and is not this app's to delete.
            let planted = format!("{name}.planted");
            let security = |action: &str, extra: &[&str]| {
                std::process::Command::new("security")
                    .args([action, "-s", SERVICE, "-a", &planted])
                    .args(extra)
                    .status()
                    .unwrap()
                    .success()
            };
            assert!(security("add-generic-password", &["-w", "planted"]));
            assert_eq!(store.add(&planted, b"ours"), Err(KeystoreError::Exists));
            assert_eq!(store.delete(&planted), Err(KeystoreError::Unavailable));
            // Its name can be listed, as names need no access.
            assert_eq!(
                store.names(&name).unwrap().map(|mut names| {
                    names.sort();
                    names
                }),
                Some(vec![name.clone(), planted.clone()])
            );
            assert!(security("delete-generic-password", &[]));

            store.delete(&name).unwrap();
            assert_eq!(store.delete(&name), Err(KeystoreError::Missing));
            assert_eq!(store.read(&name), Err(KeystoreError::Missing));
            assert_eq!(store.names(&name), Ok(Some(Vec::new())));
        }

        /// Refuses unless both `HOME` and the default keychain are other
        /// directories than the account's own, however they are spelled.
        fn assert_disposable_keychain() {
            let other = |left: &Path, right: &Path| {
                matches!(same_file::is_same_file(left, right), Ok(false))
            };
            let home = PathBuf::from(std::env::var_os("HOME").expect("HOME"));
            let account = crate::app_home::account_app_root()
                .and_then(|root| root.parent().map(Path::to_path_buf))
                .expect("the account's home");
            let listed = std::process::Command::new("security")
                .args(["default-keychain", "-d", "user"])
                .output()
                .expect("security");
            let keychain = PathBuf::from(
                String::from_utf8_lossy(&listed.stdout)
                    .trim()
                    .trim_matches('"'),
            );
            let folder = keychain.parent().expect("a keychain file");
            assert!(
                other(&home, &account) && other(folder, &account.join("Library/Keychains")),
                "run under a disposable HOME and keychain, never the person's own"
            );
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use zeroize::Zeroizing;

    use super::{Class, KeystoreError, SERVICE};

    /// The system's credential store, through `keyring`. Nothing here binds
    /// a key to the app.
    #[derive(Clone, Debug)]
    pub(in super::super) struct Store;

    impl Store {
        pub(in super::super) fn new(
            _class: Class,
            _entitled: bool,
            _bound_keychain: Option<std::path::PathBuf>,
        ) -> Self {
            Self
        }

        pub(in super::super) fn protected(&self) -> bool {
            false
        }

        /// These stores have no call that only adds, so looking first is as
        /// much as there is. Names are made from keys nobody has seen yet,
        /// so no other writer races for one.
        pub(in super::super) fn add(&self, name: &str, secret: &[u8]) -> Result<(), KeystoreError> {
            match self.read(name).map(Zeroizing::new) {
                Err(KeystoreError::Missing) => entry(name)?.set_secret(secret).map_err(refusal),
                Ok(_existing) => Err(KeystoreError::Exists),
                Err(error) => Err(error),
            }
        }

        pub(in super::super) fn read(&self, name: &str) -> Result<Vec<u8>, KeystoreError> {
            entry(name)?.get_secret().map_err(refusal)
        }

        pub(in super::super) fn delete(&self, name: &str) -> Result<(), KeystoreError> {
            entry(name)?.delete_credential().map_err(refusal)
        }

        /// `keyring` lists nothing.
        pub(in super::super) fn names(
            &self,
            _prefix: &str,
        ) -> Result<Option<Vec<String>>, KeystoreError> {
            Ok(None)
        }
    }

    pub(super) fn class() -> Class {
        Class::OsUnbound
    }

    /// Only macOS has a keychain access group.
    pub(super) fn holds_access_group() -> bool {
        false
    }

    fn entry(name: &str) -> Result<keyring::Entry, KeystoreError> {
        keyring::Entry::new(SERVICE, name).map_err(refusal)
    }

    fn refusal(error: keyring::Error) -> KeystoreError {
        match error {
            keyring::Error::NoEntry => KeystoreError::Missing,
            _ => KeystoreError::Unavailable,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::keys::test_key as key;

    /// A development build on a store that binds nothing, as tests run.
    const DEV: Build = Build {
        debug: true,
        system: Class::OsUnbound,
        entitled: false,
        bound_keychain: None,
    };

    /// A release, entitled or not, with the account's login keychain.
    fn release(system: Class, entitled: bool, login: &Path) -> Build {
        Build {
            debug: false,
            system,
            entitled,
            bound_keychain: Some(login.to_path_buf()),
        }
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
        Keystore::choose(root, Some(OsStr::new("1")), Some(account), DEV).unwrap()
    }

    /// The group every protected call names is the one the release's
    /// entitlements claim, beside the App ID it equals.
    #[test]
    fn the_access_group_is_the_one_the_release_is_entitled_to() {
        let entitlements = include_str!("../../macos-release.entitlements");
        let value_of = |key: &str| {
            let after = &entitlements[entitlements.find(&format!("<key>{key}</key>")).unwrap()..];
            let start = after.find("<string>").unwrap() + "<string>".len();
            after[start..start + after[start..].find("</string>").unwrap()].to_string()
        };
        assert_eq!(value_of("keychain-access-groups"), ACCESS_GROUP);
        assert_eq!(value_of("com.apple.application-identifier"), ACCESS_GROUP);
        assert_eq!(
            entitlements.matches("<string>").count(),
            3,
            "one group only"
        );
    }

    /// Only a build that keeps keys in the protected keychain looks for
    /// leftovers, in the account's login keychain, for this home's names. A
    /// release without the access group still keeps its keys there, so it
    /// never looks.
    #[test]
    fn only_a_bound_entitled_build_looks_for_leftovers_and_only_this_home_s() {
        let (temporary, root, _account) = roots();
        let login = temporary
            .path()
            .join("person/Library/Keychains/login.keychain-db");
        for build in [
            DEV,
            release(Class::OsUnbound, false, &login),
            release(Class::OsUnbound, true, &login),
            release(Class::OsBound, false, &login),
        ] {
            let never = |_: &Path, _: &str| -> Result<Leftovers, KeystoreError> {
                panic!("a build that keeps keys in the login keychain looked")
            };
            let looked = leftovers_in(&root, &build, never);
            assert_eq!(looked, Ok(None), "{build:?}");
        }

        let entitled = release(Class::OsBound, true, &login);
        let home = home_tag(&std::fs::canonicalize(&root).unwrap());
        let looked = leftovers_in(&root, &entitled, |looked_in, prefix| {
            assert_eq!(looked_in, login);
            assert_eq!(prefix, format!("{home}."));
            Ok(Leftovers {
                deleted: 1,
                ..Default::default()
            })
        });
        assert_eq!(looked.unwrap().map(|found| found.deleted), Some(1));
        // An account whose home can't be found has no login keychain to use.
        let never = |_: &Path, _: &str| -> Result<Leftovers, KeystoreError> { unreachable!() };
        let homeless = Build {
            bound_keychain: None,
            ..entitled
        };
        assert_eq!(
            leftovers_in(&root, &homeless, never),
            Err(KeystoreError::Unavailable)
        );
    }

    #[test]
    fn only_a_bound_key_has_the_system_ask_the_person() {
        assert!(Class::OsBound.asks());
        assert!(!Class::OsUnbound.asks());
        assert!(!Class::File.asks());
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
            let chosen = Keystore::choose(root, flag.map(OsStr::new), account, DEV).unwrap();
            assert_eq!(chosen.class(), DEV.system, "{root:?} {flag:?} {account:?}");
            assert!(matches!(chosen.place, Place::System(_)));
        }
    }

    #[test]
    fn a_release_or_a_bound_build_never_keeps_keys_in_a_file() {
        let (_temporary, qa_root, account) = roots();
        for build in [
            Build {
                debug: false,
                ..DEV
            },
            Build {
                system: Class::OsBound,
                ..DEV
            },
            Build {
                debug: false,
                system: Class::OsBound,
                ..DEV
            },
            Build {
                debug: false,
                system: Class::OsBound,
                entitled: true,
                ..DEV
            },
        ] {
            let chosen = Keystore::choose(
                &qa_root,
                Some(OsStr::new("1")),
                Some(&account),
                build.clone(),
            )
            .unwrap();
            assert_eq!(chosen.class(), build.system, "{build:?}");
            assert!(matches!(chosen.place, Place::System(_)), "{build:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_person_s_root_is_the_person_s_root() {
        let (temporary, _qa_root, account) = roots();
        let link = temporary.path().join("link");
        std::os::unix::fs::symlink(&account, &link).unwrap();
        let chosen = Keystore::choose(&link, Some(OsStr::new("1")), Some(&account), DEV).unwrap();
        assert_ne!(chosen.class(), Class::File);
    }

    /// macOS reaches the same directory through `/System/Volumes/Data`, and
    /// no path function folds that into the usual spelling.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_person_s_root_through_a_firmlink_is_the_person_s_root() {
        let (_temporary, _qa_root, account) = roots();
        let account = std::fs::canonicalize(account).unwrap();
        let firmlink = Path::new("/System/Volumes/Data").join(account.strip_prefix("/").unwrap());
        assert_eq!(std::fs::canonicalize(&firmlink).unwrap(), firmlink);
        let chosen =
            Keystore::choose(&firmlink, Some(OsStr::new("1")), Some(&account), DEV).unwrap();
        assert_ne!(chosen.class(), Class::File);
    }

    #[cfg(unix)]
    #[test]
    fn an_account_root_that_can_t_be_looked_at_is_not_elsewhere() {
        use std::os::unix::fs::PermissionsExt;

        // Permissions don't stop root, so there is nothing to show then.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let (temporary, qa_root, _account) = roots();
        let locked = temporary.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let chosen = Keystore::choose(
            &qa_root,
            Some(OsStr::new("1")),
            Some(&locked.join(".dure")),
            DEV,
        );
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_ne!(chosen.unwrap().class(), Class::File);
    }

    #[test]
    fn an_account_root_not_made_yet_is_elsewhere() {
        let (temporary, qa_root, _account) = roots();
        let fresh = temporary.path().join("fresh/.dure");
        assert_eq!(qa(&qa_root, &fresh).class(), Class::File);
    }

    #[test]
    fn a_root_that_does_not_exist_has_no_keystore() {
        let (temporary, _qa_root, account) = roots();
        let missing = temporary.path().join("missing");
        let chosen = Keystore::choose(&missing, Some(OsStr::new("1")), Some(&account), DEV);
        assert_eq!(chosen.unwrap_err(), KeystoreError::Unavailable);
    }

    #[test]
    fn the_file_store_adds_and_never_writes_over() {
        let (_temporary, root, account) = roots();
        let store = qa(&root, &account);
        assert_eq!(
            store.read(Item::Key(&key(1))).unwrap_err(),
            KeystoreError::Missing
        );
        store.add(Item::Key(&key(1)), b"first").unwrap();
        assert_eq!(
            store.add(Item::Key(&key(1)), b"second"),
            Err(KeystoreError::Exists)
        );
        assert_eq!(store.read(Item::Key(&key(1))).unwrap().as_slice(), b"first");
        store.remove(Item::Key(&key(1))).unwrap();
        store.remove(Item::Key(&key(1))).unwrap();
        assert_eq!(
            store.read(Item::Key(&key(1))).unwrap_err(),
            KeystoreError::Missing
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_file_store_is_this_account_s_alone() {
        use std::os::unix::fs::PermissionsExt;

        let (_temporary, root, account) = roots();
        let store = qa(&root, &account);
        store.add(Item::Key(&key(2)), b"seed").unwrap();
        let directory = file_directory(&root);
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&directory), 0o700);
        assert_eq!(mode(&directory.join(store.name(Item::Key(&key(2))))), 0o600);

        // A planted link is not followed, for reading or writing.
        let elsewhere = root.join("elsewhere");
        std::fs::write(&elsewhere, b"planted").unwrap();
        std::os::unix::fs::symlink(&elsewhere, directory.join(store.name(Item::Key(&key(3)))))
            .unwrap();
        assert_eq!(
            store.read(Item::Key(&key(3))).unwrap_err(),
            KeystoreError::Unavailable
        );
        assert_eq!(
            store.add(Item::Key(&key(3)), b"seed"),
            Err(KeystoreError::Exists)
        );
        assert_eq!(std::fs::read(&elsewhere).unwrap(), b"planted");
    }

    #[test]
    fn two_homes_never_name_one_key_alike() {
        let (temporary, root, account) = roots();
        let other = temporary.path().join("other/.dure");
        std::fs::create_dir_all(&other).unwrap();
        let (first, second) = (qa(&root, &account), qa(&other, &account));
        assert_ne!(
            first.name(Item::Key(&key(4))),
            second.name(Item::Key(&key(4)))
        );

        // The system's store is one place for every home: only the name
        // keeps another home, or a copy of this one, from finding a key.
        first.add(Item::Key(&key(4)), b"seed").unwrap();
        let other_home_same_place = Keystore {
            home: second.home.clone(),
            ..first.clone()
        };
        assert_eq!(
            other_home_same_place.read(Item::Key(&key(4))).unwrap_err(),
            KeystoreError::Missing
        );
    }

    #[test]
    fn a_name_is_the_home_and_the_whole_key() {
        let (_temporary, root, account) = roots();
        let store = qa(&root, &account);
        let name = store.name(Item::Key(&key(0xab)));
        let (home, key_text) = name.split_once('.').unwrap();
        assert_eq!(home.len(), 32);
        assert!(home.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(key_text, key(0xab).to_string());
        // The same home, however it is spelled, has one tag.
        let spelled = root.join("..").join(".dure");
        assert_eq!(qa(&spelled, &account).name(Item::Key(&key(0xab))), name);

        // A seal is named apart from every key.
        let seal = store.name(Item::Seal {
            record: "0f",
            generation: 7,
        });
        assert_eq!(seal, format!("{home}.seal.0f.7"));
    }
}
