//! Where this device keeps team keys, passwords and keys for a project
//! (`hub/kept_values.rs`), and connected app sign-ins (`app_sign_in.rs`).
//!
//! The system's credential store holds them, except in a disposable test
//! root, where a plain file does. How much either protects depends on the
//! build, and the keystore class says it: the class is signed into each
//! device certificate, so the host and every member can see it (contract D0,
//! section 2).
//!
//! A bound macOS release with the app's access group keeps team keys and
//! seals in the data-protection keychain. Other bound items stay in the
//! login keychain by path, independent of the user's default keychain.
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

#[cfg(target_os = "macos")]
mod protected;

#[cfg(any(target_os = "macos", test))]
const ACCESS_GROUP: &str = "8L5WFHS4F9.io.hebbian.ade";

const SERVICE: &str = "io.hebbian.ade.team";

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
    /// The credential store takes no value this long.
    TooLong,
}

impl fmt::Display for KeystoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Exists => "a key with this name already exists",
            Self::Missing => "the key is not in the keystore",
            Self::Unavailable => "the keystore is not available",
            Self::TooLong => "the keystore takes nothing this long",
        })
    }
}

impl std::error::Error for KeystoreError {}

/// What a keystore item holds, which decides its name.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Item<'a> {
    /// The seed of a key, named by its public half.
    Key(&'a PublicKey),
    /// The app's own signing key uses the same name format, outside team storage.
    AppKey(&'a PublicKey),
    /// The key and counter that seal one record at one generation
    /// (`seal.rs`). Each generation is a new item.
    Seal { record: &'a str, generation: u64 },
    /// A value the person keeps for a project, by its entry's random ID.
    Kept(&'a str),
    /// A connected app's sign-in. Only the system store may hold one.
    Connection(&'a dure_app::app_sign_in::ConnectionIdV1),
    /// Account labels and grants. Alternate between two add-only slots.
    MailIndex(bool),
}

/// The active team store also selects the record directory and the hub's
/// hosting mode. A keychain error never changes this process-wide choice.
pub(crate) fn protects_teams() -> Result<bool, KeystoreError> {
    #[cfg(target_os = "macos")]
    {
        static PROTECTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if let Some(&choice) = PROTECTED.get() {
            return Ok(choice);
        }
        // Only cache a known answer. A later request may try the system again.
        let choice = team_store(platform::class(), protected::holds_access_group())?;
        Ok(*PROTECTED.get_or_init(|| choice))
    }
    #[cfg(not(target_os = "macos"))]
    Ok(false)
}

#[cfg(any(target_os = "macos", test))]
fn team_store(class: Class, group: Result<bool, KeystoreError>) -> Result<bool, KeystoreError> {
    // A positive entitlement with an unverified signature is never a
    // reason to read unprotected records.
    match group? {
        true if class != Class::OsBound => Err(KeystoreError::Unavailable),
        held => Ok(held),
    }
}

/// What the running build may use: decided when it was compiled, and by its
/// signature.
#[derive(Clone, Debug)]
pub(crate) struct Build {
    /// A development build. Only one may keep keys in a file: in a release
    /// the variable would be one more way for another program to move a
    /// person's new keys out of the system's store.
    pub(crate) debug: bool,
    /// The class of the system's store for this build.
    pub(crate) system: Class,
    /// Where a build the system binds keys to keeps them on macOS: the
    /// account's login keychain. `None` when it can't be found, and then
    /// nothing is kept.
    pub(crate) bound_keychain: Option<PathBuf>,
}

impl Build {
    fn this() -> Self {
        Self {
            debug: cfg!(debug_assertions),
            system: platform::class(),
            bound_keychain: crate::app_home::account_home().map(|home| {
                home.join("Library")
                    .join("Keychains")
                    .join("login.keychain-db")
            }),
        }
    }
}

// The account owner and its store outlive any one attempt. Scope the
// request to the synchronous work on this thread, including cleanup.
tokio::task_local! {
    static NO_PROMPTS: ();
}

pub(crate) fn without_prompts<T>(operation: impl FnOnce() -> T) -> T {
    NO_PROMPTS.sync_scope((), operation)
}

pub(crate) fn prompts_allowed() -> bool {
    NO_PROMPTS.try_with(|_| ()).is_err()
}

// The keychain switch is process-wide. Interactive callers (including
// SSH) may share it. A background call yields to any dialog in progress.
#[cfg(target_os = "macos")]
static INTERACTION: std::sync::RwLock<()> = std::sync::RwLock::new(());

#[cfg(target_os = "macos")]
pub(crate) fn interactive() -> std::sync::RwLockReadGuard<'static, ()> {
    INTERACTION
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn system_call<T>(
    operation: impl FnOnce() -> Result<T, KeystoreError>,
) -> Result<T, KeystoreError> {
    if prompts_allowed() {
        #[cfg(target_os = "macos")]
        let _interactive = interactive();
        return operation();
    }
    #[cfg(target_os = "macos")]
    {
        use security_framework::os::macos::keychain::SecKeychain;
        let _exclusive = INTERACTION
            .try_write()
            .map_err(|_| KeystoreError::Unavailable)?;
        let _quiet =
            SecKeychain::disable_user_interaction().map_err(|_| KeystoreError::Unavailable)?;
        operation()
    }
    // Other system stores have no quiet mode here. Apps requires an
    // OS-bound store and doesn't start its workers on these platforms.
    #[cfg(not(target_os = "macos"))]
    Err(KeystoreError::Unavailable)
}

/// The keystore of one app home, as this build may use it.
#[derive(Clone, Debug)]
pub struct Keystore {
    class: Class,
    place: Place,
    protected_teams: bool,
    /// Stands for the app home in every key's name.
    home: String,
}

#[derive(Clone, Debug)]
enum Place {
    System(platform::Store),
    File(PathBuf),
}

impl Keystore {
    /// Only opening a team's records depends on knowing the access group.
    /// A failed entitlement lookup must never reopen the trial directory.
    pub(crate) fn for_teams(app_root: &Path) -> Result<Self, KeystoreError> {
        let mut store = Self::for_app_root(app_root)?;
        store.protected_teams = protects_teams()?;
        Ok(store)
    }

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

    /// Where the app at `app_root` keeps a key that is not a team's: the system's
    /// store where only this app may use it there, and otherwise a file that only
    /// this account reads. A store that binds nothing would protect it no better,
    /// and may be locked or missing.
    pub(crate) fn of_the_app(app_root: &Path) -> Result<Self, KeystoreError> {
        let root = std::fs::canonicalize(app_root).map_err(|_| KeystoreError::Unavailable)?;
        let home = home_tag(&root);
        let Build {
            system,
            bound_keychain,
            ..
        } = Build::this();
        let (class, place) = match system {
            Class::OsBound => (
                system,
                Place::System(platform::Store::new(system, bound_keychain)),
            ),
            Class::OsUnbound | Class::File => (Class::File, Place::File(root.join("app-keys"))),
        };
        Ok(Self {
            class,
            place,
            home,
            protected_teams: false,
        })
    }

    pub(crate) fn choose(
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
                protected_teams: false,
                home,
            });
        }
        Ok(Self {
            class: build.system,
            place: Place::System(platform::Store::new(build.system, build.bound_keychain)),
            protected_teams: false,
            home,
        })
    }

    /// Both stores have the same certificate class. Never use the class
    /// alone to open records sealed by a different store.
    pub(crate) fn protected(&self) -> bool {
        self.protected_teams
    }

    fn team_place(&self) -> &Place {
        #[cfg(target_os = "macos")]
        if self.protected() {
            static PROTECTED: Place = Place::System(platform::Store::Protected);
            return &PROTECTED;
        }
        &self.place
    }

    fn place_for(&self, item: Item<'_>) -> &Place {
        match item {
            Item::Key(_) | Item::Seal { .. } => self.team_place(),
            Item::AppKey(_) | Item::MailIndex(_) | Item::Connection(_) | Item::Kept(_) => {
                &self.place
            }
        }
    }

    /// What this keystore declares in a device certificate.
    pub fn class(&self) -> Class {
        self.class
    }

    /// An installed but locked store may already contain grants. Only
    /// positive evidence of absence allows a temporary account instead.
    pub(crate) fn absent(&self) -> bool {
        #[cfg(target_os = "macos")]
        if let Place::System(platform::Store::Login(Some(path))) = &self.place {
            return matches!(path.try_exists(), Ok(false));
        }
        self.class == Class::File
    }

    /// Keeps a new item. It always makes one: an item that is already there
    /// keeps the access its maker gave it, so a program that made one first
    /// could read a secret written into it.
    pub(crate) fn add(&self, item: Item<'_>, secret: &[u8]) -> Result<(), KeystoreError> {
        let name = self.name(item);
        match self.place_for(item) {
            Place::System(store) => system_call(|| store.add(&name, secret)),
            Place::File(directory) => file::add(directory, &name, secret),
        }
    }

    pub(crate) fn read(&self, item: Item<'_>) -> Result<Zeroizing<Vec<u8>>, KeystoreError> {
        let name = self.name(item);
        match self.place_for(item) {
            Place::System(store) => system_call(|| store.read(&name)),
            Place::File(directory) => file::read(directory, &name),
        }
        .map(Zeroizing::new)
    }

    /// Deletes an item that is there: one that is not is `Missing`.
    pub(crate) fn delete(&self, item: Item<'_>) -> Result<(), KeystoreError> {
        let name = self.name(item);
        match self.place_for(item) {
            Place::System(store) => system_call(|| store.delete(&name)),
            Place::File(directory) => file::remove(directory, &name),
        }
    }

    /// Deletes an item. One that is already gone is deleted.
    pub(crate) fn remove(&self, item: Item<'_>) -> Result<(), KeystoreError> {
        match self.delete(item) {
            Err(KeystoreError::Missing) => Ok(()),
            result => result,
        }
    }

    /// Every seal this app home holds, as (record, generation), read from
    /// their names only. `None` from a store that can't list them.
    pub(crate) fn seals(&self) -> Result<Option<Vec<(String, u64)>>, KeystoreError> {
        let prefix = format!("{}.seal.", self.home);
        let names = match self.team_place() {
            Place::System(store) => system_call(|| store.names(&prefix))?,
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
            Item::Key(key) | Item::AppKey(key) => format!("{}.{key}", self.home),
            Item::Seal { record, generation } => {
                format!("{}.seal.{record}.{generation}", self.home)
            }
            Item::MailIndex(slot) => format!("{}.mail-index.{}", self.home, u8::from(slot)),
            Item::Kept(entry) => format!("{}.kept.{entry}", self.home),
            Item::Connection(id) => format!("{}.connection.{}", self.home, id.as_str()),
        }
    }
}

/// A disposable QA root and its file store, for the tests of every module
/// that keeps something in a keystore.
#[cfg(test)]
pub(crate) fn test_file_store() -> (tempfile::TempDir, Keystore) {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("qa/.dure");
    std::fs::create_dir_all(&root).unwrap();
    let account = temporary.path().join("account/.dure");
    let build = Build {
        debug: true,
        system: Class::OsUnbound,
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

/// Keys as files that only this account can open.
mod file {
    use std::fs::OpenOptions;
    use std::io::{ErrorKind, Read, Write};
    use std::path::Path;

    use super::KeystoreError;

    fn refusal(error: std::io::Error) -> KeystoreError {
        match error.kind() {
            ErrorKind::AlreadyExists => KeystoreError::Exists,
            ErrorKind::NotFound => KeystoreError::Missing,
            _ => KeystoreError::Unavailable,
        }
    }

    pub(super) fn add(directory: &Path, name: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        dure_private_files::create_private_folders(directory).map_err(refusal)?;
        let mut file =
            dure_private_files::create_private_file(&directory.join(name)).map_err(refusal)?;
        file.write_all(secret)
            .and_then(|()| file.sync_all())
            .map_err(refusal)
    }

    /// A seed or a seal is a few dozen bytes of a regular file, and a kept value
    /// at most what a person may give an agent.
    pub(super) fn read(directory: &Path, name: &str) -> Result<Vec<u8>, KeystoreError> {
        const MAX_SECRET_BYTES: u64 = dure_hub_protocol::secret::MAX_VALUE_BYTES as u64;
        let file = dure_private_files::open_without_following(
            &directory.join(name),
            OpenOptions::new().read(true),
        )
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
    use std::path::PathBuf;

    use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
    use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement};
    use security_framework::os::macos::keychain::SecKeychain;

    use security_framework_sys::base::{
        errSecDuplicateItem as DUPLICATE_ITEM, errSecItemNotFound as ITEM_NOT_FOUND,
    };

    use super::{protected, Class, KeystoreError, SERVICE};

    /// A release: Developer ID, this team, this app. An item's access list
    /// names the signature of the build that made it, so a build anybody can
    /// make again protects nothing.
    const RELEASE: &str = dure_code_signature::released!("io.hebbian.ade");

    /// The keychain this build keeps its items in. Every call names it, so
    /// none follows a default another program set.
    #[derive(Clone, Debug)]
    pub(crate) enum Store {
        /// The default keychain, for a build nothing binds keys to: a
        /// disposable `HOME` brings its own.
        Default,
        /// The account's login keychain, by path. `None`: it was not found,
        /// and nothing is kept.
        Login(Option<PathBuf>),
        Protected,
    }

    impl Store {
        pub(crate) fn new(class: Class, bound_keychain: Option<PathBuf>) -> Self {
            match class {
                Class::OsBound => Self::Login(bound_keychain),
                Class::OsUnbound | Class::File => Self::Default,
            }
        }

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
        pub(crate) fn add(&self, name: &str, secret: &[u8]) -> Result<(), KeystoreError> {
            if matches!(self, Self::Protected) {
                return protected::add(name, secret);
            }
            self.keychain()?
                .add_generic_password(SERVICE, name, secret)
                .map_err(|error| match error.code() {
                    DUPLICATE_ITEM => KeystoreError::Exists,
                    _ => KeystoreError::Unavailable,
                })
        }

        pub(crate) fn read(&self, name: &str) -> Result<Vec<u8>, KeystoreError> {
            if matches!(self, Self::Protected) {
                return protected::read(name);
            }
            match self.keychain()?.find_generic_password(SERVICE, name) {
                Ok((secret, _item)) => Ok(secret.to_vec()),
                Err(error) if error.code() == ITEM_NOT_FOUND => Err(KeystoreError::Missing),
                Err(_) => Err(KeystoreError::Unavailable),
            }
        }

        /// The system's answer: `keyring` drops the status of the delete it
        /// makes.
        pub(crate) fn delete(&self, name: &str) -> Result<(), KeystoreError> {
            if matches!(self, Self::Protected) {
                return protected::delete(name);
            }
            ItemSearchOptions::new()
                .class(ItemClass::generic_password())
                .keychains(&[self.keychain()?])
                .service(SERVICE)
                .account(name)
                .delete()
                .map_err(|error| match error.code() {
                    ITEM_NOT_FOUND => KeystoreError::Missing,
                    _ => KeystoreError::Unavailable,
                })
        }

        /// The names of this service's items that begin with `prefix`. Only
        /// their attributes are read, which no access list guards.
        pub(crate) fn names(&self, prefix: &str) -> Result<Option<Vec<String>>, KeystoreError> {
            if matches!(self, Self::Protected) {
                return protected::names(prefix).map(Some);
            }
            let found = ItemSearchOptions::new()
                .class(ItemClass::generic_password())
                .keychains(&[self.keychain()?])
                .service(SERVICE)
                .load_attributes(true)
                .limit(Limit::All)
                .search();
            let items = match found {
                Ok(items) => items,
                Err(error) if error.code() == ITEM_NOT_FOUND => Vec::new(),
                Err(_) => return Err(KeystoreError::Unavailable),
            };
            Ok(Some(
                items
                    .iter()
                    .filter_map(|item| item.simplify_dict()?.remove("acct"))
                    .filter(|name| name.starts_with(prefix))
                    .collect(),
            ))
        }
    }

    pub(super) fn class() -> Class {
        // The hub and every keystore must agree for the process lifetime.
        static CLASS: std::sync::LazyLock<Class> = std::sync::LazyLock::new(|| {
            if satisfies(RELEASE) {
                Class::OsBound
            } else {
                Class::OsUnbound
            }
        });
        *CLASS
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
        use std::path::{Path, PathBuf};

        use super::*;

        #[test]
        fn a_test_build_is_not_bound() {
            assert!(RELEASE.parse::<SecRequirement>().is_ok());
            assert_eq!(class(), Class::OsUnbound);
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

        #[test]
        #[ignore = "creates a keychain, requires a disposable HOME"]
        fn a_locked_keychain_refuses_background_saves_without_a_dialog() {
            use crate::keystore::{
                interactive, system_call, without_prompts, Build, Item, Keystore,
            };
            use std::time::{Duration, Instant};

            let home = PathBuf::from(std::env::var_os("HOME").unwrap());
            let account = crate::app_home::account_home().unwrap();
            assert!(matches!(same_file::is_same_file(&home, account), Ok(false)));
            let scratch = tempfile::tempdir_in(&home).unwrap();
            let path = scratch.path().join("scratch.keychain-db");
            let security = |args: &[&str]| {
                assert!(std::process::Command::new("security")
                    .args(args)
                    .arg(&path)
                    .status()
                    .unwrap()
                    .success());
            };
            security(&["create-keychain", "-p", "scratch"]);
            security(&["lock-keychain"]);
            let store = Keystore::choose(
                scratch.path(),
                None,
                None,
                Build {
                    debug: true,
                    system: Class::OsBound,
                    bound_keychain: Some(path.clone()),
                },
            )
            .unwrap();
            let save = || store.add(Item::MailIndex(false), b"restricted");
            let start = Instant::now();
            assert_eq!(without_prompts(save), Err(KeystoreError::Unavailable));
            assert!(start.elapsed() < Duration::from_secs(1));
            security(&["unlock-keychain", "-p", "scratch"]);
            // A concurrent press keeps its dialog. The worker can try later.
            let press = interactive();
            assert!(SecKeychain::user_interaction_allowed().unwrap());
            assert_eq!(without_prompts(save), Err(KeystoreError::Unavailable));
            drop(press);
            without_prompts(save).unwrap();
            assert!(system_call(|| Ok(SecKeychain::user_interaction_allowed().unwrap())).unwrap());
            assert_eq!(&*store.read(Item::MailIndex(false)).unwrap(), b"restricted");
            security(&["delete-keychain"]);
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

#[cfg(target_os = "linux")]
pub(crate) mod linux;

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::path::PathBuf;

    use zeroize::Zeroizing;

    use super::{Class, KeystoreError, SERVICE};

    /// The system's credential store, through `keyring`. Nothing here binds
    /// a key to the app.
    #[derive(Clone, Debug)]
    pub(crate) struct Store;

    impl Store {
        pub(crate) fn new(_class: Class, _bound_keychain: Option<PathBuf>) -> Self {
            Self
        }

        /// These stores have no call that only adds, so looking first is as
        /// much as there is. Names are made from keys nobody has seen yet,
        /// so no other writer races for one.
        pub(crate) fn add(&self, name: &str, secret: &[u8]) -> Result<(), KeystoreError> {
            match self.read(name).map(Zeroizing::new) {
                Err(KeystoreError::Missing) => entry(name)?.set_secret(secret).map_err(refusal),
                Ok(_existing) => Err(KeystoreError::Exists),
                Err(error) => Err(error),
            }
        }

        pub(crate) fn read(&self, name: &str) -> Result<Vec<u8>, KeystoreError> {
            entry(name)?.get_secret().map_err(refusal)
        }

        pub(crate) fn delete(&self, name: &str) -> Result<(), KeystoreError> {
            entry(name)?.delete_credential().map_err(refusal)
        }

        /// `keyring` lists nothing.
        pub(crate) fn names(&self, _prefix: &str) -> Result<Option<Vec<String>>, KeystoreError> {
            Ok(None)
        }
    }

    pub(super) fn class() -> Class {
        Class::OsUnbound
    }

    #[cfg(target_os = "linux")]
    fn entry(name: &str) -> Result<super::linux::Entry<'_>, KeystoreError> {
        Ok(super::linux::Entry::new(SERVICE, name))
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    fn entry(name: &str) -> Result<keyring::Entry, KeystoreError> {
        keyring::Entry::new(SERVICE, name).map_err(refusal)
    }

    /// A credential of this computer. The store's own default follows the
    /// person to every computer of their domain.
    #[cfg(windows)]
    fn entry(name: &str) -> Result<keyring_core::Entry, KeystoreError> {
        if keyring::Entry::store_status().is_err() {
            return Err(KeystoreError::Unavailable);
        }
        let here = std::collections::HashMap::from([("persistence", "Local")]);
        keyring_core::Entry::new_with_modifiers(SERVICE, name, &here).map_err(refusal)
    }

    /// Once by hand on a throwaway computer: the store there is the account's.
    #[cfg(all(test, windows))]
    #[test]
    #[ignore = "writes to the account's credential store"]
    fn a_credential_from_before_is_read_and_a_new_one_stays_on_this_computer() {
        let store = Store;
        let name = |of: &str| format!("test.{}.{of}", std::process::id());
        let (before, new) = (name("before"), name("new"));
        // As versions before this one kept a team's key.
        let old = keyring::Entry::new(SERVICE, &before).unwrap();
        old.set_secret(b"first").unwrap();
        assert_eq!(store.read(&before).unwrap(), b"first");
        assert_eq!(store.add(&before, b"second"), Err(KeystoreError::Exists));
        store.delete(&before).unwrap();
        assert_eq!(store.read(&before), Err(KeystoreError::Missing));

        store.add(&new, b"mk-4625").unwrap();
        assert_eq!(store.read(&new).unwrap(), b"mk-4625");
        let kept = entry(&new).unwrap().get_attributes().unwrap();
        assert_eq!(kept.get("persistence").map(String::as_str), Some("Local"));
        store.delete(&new).unwrap();
        assert_eq!(store.read(&new), Err(KeystoreError::Missing));
        let long = store.add(&new, &[b'x'; 4096]);
        assert_eq!(long, Err(KeystoreError::TooLong));
    }

    fn refusal(error: keyring::Error) -> KeystoreError {
        match error {
            keyring::Error::NoEntry => KeystoreError::Missing,
            keyring::Error::TooLong(..) => KeystoreError::TooLong,
            _ => KeystoreError::Unavailable,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::team::test_key as key;

    /// A development build on a store that binds nothing, as tests run.
    const DEV: Build = Build {
        debug: true,
        system: Class::OsUnbound,
        bound_keychain: None,
    };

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
    fn a_failed_signature_or_group_lookup_never_selects_trial_records() {
        let failed = Err(KeystoreError::Unavailable);
        for class in [Class::OsBound, Class::OsUnbound] {
            assert_eq!(team_store(class, failed), failed);
            assert_eq!(team_store(class, Ok(false)), Ok(false));
        }
        assert_eq!(team_store(Class::OsUnbound, Ok(true)), failed);
        assert_eq!(team_store(Class::OsBound, Ok(true)), Ok(true));
    }

    /// The group every protected call names is the one the release's
    /// entitlements claim, beside the App ID it equals.
    #[test]
    fn the_access_group_is_the_one_the_release_is_entitled_to() {
        let entitlements = include_str!("../macos-release.entitlements");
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

    #[cfg(target_os = "macos")]
    #[test]
    fn only_organization_keys_and_seals_switch_stores() {
        use dure_app::app_sign_in::ConnectionIdV1;
        let (temp, _, _) = roots();
        let mut store = Keystore::choose(
            temp.path(),
            None,
            None,
            Build {
                debug: false,
                system: Class::OsBound,
                bound_keychain: None,
            },
        )
        .unwrap();
        let key = key(1);
        let id = ConnectionIdV1::parse("0123456789abcdef0123456789abcdef").unwrap();
        let team = [
            Item::Key(&key),
            Item::Seal {
                record: "record",
                generation: 1,
            },
        ];
        let others = [
            Item::AppKey(&key),
            Item::Connection(&id),
            Item::Kept("entry"),
            Item::MailIndex(false),
            Item::MailIndex(true),
        ];
        assert!(!store.protected());
        assert!(team.iter().chain(&others).all(|item| matches!(
            store.place_for(*item),
            Place::System(platform::Store::Login(_))
        )));
        store.protected_teams = true;
        assert!(team.iter().all(|item| matches!(
            store.place_for(*item),
            Place::System(platform::Store::Protected)
        )));
        assert!(others.iter().all(|item| matches!(
            store.place_for(*item),
            Place::System(platform::Store::Login(_))
        )));
        assert_eq!(store.name(Item::Key(&key)), store.name(Item::AppKey(&key)));
        // Neither mode even opens the other directory's lock.
        let team = temp.path().join("team");
        let legacy = team.join("organizations");
        let protected = team.join("organizations-protected");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::create_dir_all(&protected).unwrap();
        let list = |store| crate::team::Organizations::new(temp.path(), store).list();
        assert!(list(store.clone()).unwrap().is_empty());
        assert!(protected.join(".lock").exists());
        assert!(!legacy.join(".lock").exists());
        store.protected_teams = false;
        assert!(list(store).unwrap().is_empty());
        assert!(legacy.join(".lock").exists());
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
                system: Class::OsUnbound,
                bound_keychain: None,
            },
            Build {
                debug: true,
                system: Class::OsBound,
                bound_keychain: None,
            },
            Build {
                debug: false,
                system: Class::OsBound,
                bound_keychain: None,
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

    #[cfg(windows)]
    #[test]
    fn the_app_s_own_key_opens_for_this_account_only_also_in_a_wider_folder() {
        use crate::managed_hooks::windows_tests::{
            folder_open_to_all, opens_for_this_account_only,
        };

        let (home, _) = folder_open_to_all("other");
        let store = Keystore::of_the_app(home.path()).unwrap();
        store.add(Item::Key(&key(2)), b"seed").unwrap();
        let directory = home.path().join("app-keys");
        assert!(opens_for_this_account_only(&directory));
        assert!(opens_for_this_account_only(
            &directory.join(store.name(Item::Key(&key(2))))
        ));
        assert_eq!(store.read(Item::Key(&key(2))).unwrap().as_slice(), b"seed");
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
