//! Where this phone keeps its credentials: the token each paired computer
//! knows it by ([`crate::hub_store`]) and the SSH private keys it signs in
//! with ([`crate::identity_store`]).
//!
//! On iOS they are Keychain items (generic passwords) kept to this device:
//! `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`, never synchronized, so
//! a backup cannot carry them to another device. Computer tokens are in the
//! App Group's access group, because the notification service extension asks
//! the computer about an alert with one ([`crate::alert_content`]); SSH keys
//! stay in the app's own group. A fresh install clears what an earlier
//! install of the app left in the Keychain ([`start_clear`]), since the
//! Keychain outlives deleting the app; a reset clears it the same way
//! ([`forget_all`]).
//!
//! On Android each one is a file in the configuration folder, sealed with
//! AES-GCM under a key that cannot leave this device's Keystore and goes
//! when the app is uninstalled ([`sealed_files`], [`android`]). The store
//! opens at start ([`start_clear`]).
//!
//! Whether the app has a store for a kind is decided once per run, by asking
//! it at start ([`platform`]). Without one (no store on this platform, a
//! Keychain this app has no access to, or, while nothing is sealed yet, a
//! Keystore that cannot read or make a key) the files in the configuration
//! folder hold the credentials, kept out of device backups
//! ([`crate::device_backup`]). With one, every error is an error: a refused
//! read never means the credential is not there.
//!
//! The stores move what an older build left in files at the first start with
//! a credential store, and a credential leaves its file only after the store
//! reads back the same bytes ([`keep`]). Whatever fails, the file keeps it.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

#[cfg(all(not(test), target_os = "android"))]
mod android;
#[cfg(any(test, target_os = "android"))]
pub mod sealed_files;

/// What the person knows this platform's credential store as.
pub const STORE_NAME: &str = if cfg!(target_os = "android") {
    "keystore"
} else {
    "keychain"
};

/// What a credential is, which also decides who may read it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CredentialKind {
    /// A paired computer's token for this phone, by the computer's id.
    ComputerToken,
    /// An SSH private key, by its file name in the identities folder.
    SshKey,
}

impl CredentialKind {
    pub const ALL: [Self; 2] = [Self::ComputerToken, Self::SshKey];

    /// The name its clear marker carries.
    const fn name(self) -> &'static str {
        match self {
            Self::ComputerToken => "computer-token",
            Self::SshKey => "ssh-key",
        }
    }

    const fn place(self) -> usize {
        match self {
            Self::ComputerToken => 0,
            Self::SshKey => 1,
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum CredentialError {
    /// The phone is locked and has not been unlocked since it started: the
    /// store holds the credential but cannot give it yet.
    Locked,
    /// This app has no store to use here, with the platform's status code.
    /// Only the ask at start decides on it ([`platform`]); after that it is
    /// an error like any other.
    Unavailable(i32),
    /// The platform refused, with its status code.
    Refused(i32),
    /// The store gave back something other than the bytes it was given.
    NotReadBack,
    /// A fresh install's clear of what an earlier install left is not done
    /// yet ([`start_clear`]): the store is not asked until it is.
    ClearPending,
    /// The key the credentials were sealed under is not in the store, and
    /// none is made while any is sealed ([`sealed_files`]).
    KeyMissing,
}

impl fmt::Display for CredentialError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked => write!(
                formatter,
                "the {STORE_NAME} is locked until the phone is unlocked"
            ),
            Self::Unavailable(status) => {
                write!(formatter, "the {STORE_NAME} is not available ({status})")
            }
            Self::Refused(status) => write!(formatter, "the {STORE_NAME} refused ({status})"),
            Self::NotReadBack => write!(
                formatter,
                "the {STORE_NAME} did not give the credential back"
            ),
            Self::ClearPending => write!(
                formatter,
                "the {STORE_NAME} still holds what an earlier install of the app left"
            ),
            Self::KeyMissing => write!(
                formatter,
                "the {STORE_NAME} no longer has the key the credentials were sealed with; \
                 Reset device in Settings, then pair again"
            ),
        }
    }
}

impl std::error::Error for CredentialError {}

pub trait CredentialStore: Send + Sync {
    fn read(&self, kind: CredentialKind, name: &str) -> Result<Option<Vec<u8>>, CredentialError>;
    fn write(&self, kind: CredentialKind, name: &str, value: &[u8]) -> Result<(), CredentialError>;
    /// Removing what is not there is not an error.
    fn remove(&self, kind: CredentialKind, name: &str) -> Result<(), CredentialError>;
    fn names(&self, kind: CredentialKind) -> Result<Vec<String>, CredentialError>;
    /// Whether a credential this store could not keep may be kept in a plain
    /// file instead. A store that seals its credentials says no while any is
    /// sealed ([`sealed_files`]): the caller returns the error.
    fn may_keep_in_files(&self) -> bool {
        true
    }
}

/// Write `value` under `name` and read it back: `Ok` only when the store now
/// holds exactly these bytes, so a caller may let go of its own copy.
pub fn keep(
    store: &dyn CredentialStore,
    kind: CredentialKind,
    name: &str,
    value: &[u8],
) -> Result<(), CredentialError> {
    store.write(kind, name, value)?;
    match store.read(kind, name)? {
        Some(read) if read == value => Ok(()),
        _ => Err(CredentialError::NotReadBack),
    }
}

/// The store this app keeps `kind`'s credentials in, where it has one.
///
/// While a clear of `kind` is pending ([`start_clear`], [`forget_all`]) it
/// is finished first, and until it is every ask is refused with
/// [`CredentialError::ClearPending`]: nothing an earlier install, or this
/// phone before a reset, left is read, and nothing is kept beside it.
pub fn platform(kind: CredentialKind) -> Option<&'static dyn CredentialStore> {
    let store = available(kind)?;
    match pending_clear().finish(kind, store) {
        Ok(()) => Some(store),
        Err(_) => Some(&NotYetCleared),
    }
}

/// This platform's store, whatever the ask at start found.
fn platform_store() -> Option<&'static dyn CredentialStore> {
    #[cfg(test)]
    {
        testing::current()
    }
    #[cfg(all(not(test), target_os = "ios"))]
    {
        Some(&keychain::Keychain)
    }
    // Once start opened it ([`start_clear`]).
    #[cfg(all(not(test), target_os = "android"))]
    {
        android::store()
    }
    #[cfg(all(not(test), not(any(target_os = "ios", target_os = "android"))))]
    {
        None
    }
}

/// The store `kind`'s credentials are kept in this run: the platform's,
/// unless the first ask this run found it not available ([`answers`]).
fn available(kind: CredentialKind) -> Option<&'static dyn CredentialStore> {
    let store = platform_store()?;
    decided(kind, || answers(store, kind)).then_some(store)
}

/// The ask at start's answer for `kind`, made once per run.
fn decided(kind: CredentialKind, ask: impl FnOnce() -> bool) -> bool {
    #[cfg(test)]
    {
        testing::decided(kind, ask)
    }
    #[cfg(not(test))]
    {
        use std::sync::OnceLock;
        static HAS: [OnceLock<bool>; 2] = [OnceLock::new(), OnceLock::new()];
        *HAS[kind.place()].get_or_init(|| {
            let has = ask();
            if !has {
                eprintln!(
                    "The {STORE_NAME} is not available for {} this run; files keep them",
                    kind.name()
                );
            }
            has
        })
    }
}

/// How many times the ask at start is made before a store that says it is
/// not available is taken at its word.
const ASKS_AT_START: u32 = 3;

/// Whether `store` holds `kind`'s credentials for this app: any answer but
/// [`CredentialError::Unavailable`] says it does (a list, locked, another
/// refusal). Asked a few times, so a passing refusal does not leave a run
/// working from files alone.
fn answers(store: &dyn CredentialStore, kind: CredentialKind) -> bool {
    for ask in 1..=ASKS_AT_START {
        if !unavailable(store, kind) {
            return true;
        }
        if ask < ASKS_AT_START && !cfg!(test) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    false
}

fn unavailable(store: &dyn CredentialStore, kind: CredentialKind) -> bool {
    matches!(store.names(kind), Err(CredentialError::Unavailable(_)))
}

/// Whether this app has no store for `kind` right now: asked again, not the
/// answer at start. A pairing key is minted into a file only while this
/// holds, so a store that answers again is never written over by a key it
/// was not asked for.
pub fn none_now(kind: CredentialKind) -> bool {
    platform_store().is_none_or(|store| unavailable(store, kind))
}

/// The folder in the configuration folder Android's sealed credentials are in.
#[cfg(any(test, target_os = "android"))]
pub const SEALED_FOLDER: &str = "credentials";

/// The files in the configuration folder that say a clear of each kind is
/// not done yet: this prefix and the kind's name.
pub const CLEAR_PENDING_PREFIX: &str = "credentials-clear-pending-";

fn marker(folder: &Path, kind: CredentialKind) -> PathBuf {
    folder.join(format!("{CLEAR_PENDING_PREFIX}{}", kind.name()))
}

/// At start, open this platform's store (Android's sealed files are in
/// `folder`, the configuration folder), and clear what an earlier install of
/// the app left in it: the Keychain outlives deleting the app.
///
/// A fresh start (`fresh`: no configuration folder before it) marks every
/// kind pending in `folder`, whatever the store answers now, so an upgrade
/// is never cleared and a store that is not available yet is cleared once
/// it is. Any start finds the marks, and each kind is cleared before its
/// store is first asked ([`platform`]); its mark goes only then. What kept a
/// clear from finishing now is returned.
pub fn start_clear(folder: &Path, fresh: bool) -> Result<(), String> {
    #[cfg(all(not(test), target_os = "android"))]
    android::open(&folder.join(SEALED_FOLDER));
    if platform_store().is_none() {
        return Ok(());
    }
    let mut outcome = Ok(());
    for kind in CredentialKind::ALL {
        let marker = marker(folder, kind);
        if fresh {
            if let Err(error) = write_marker(&marker) {
                outcome = outcome.and(Err(format!(
                    "could not mark the clear of {} as pending: {error}",
                    kind.name()
                )));
            }
        }
        if fresh || marker.exists() {
            pending_clear().mark(kind, marker);
        }
    }
    outcome.and(finish_available().map_err(|error| error.to_string()))
}

/// Forget every credential this phone keeps in the platform's store, after
/// a reset: as at a fresh start, every kind is marked pending in `folder`,
/// the configuration folder that now starts empty, and cleared before it
/// is next used. A kind with no store this run stays marked, and is cleared
/// once there is one. The first failure of a kind that has a store, or of a
/// mark that could not be kept, is returned.
pub fn forget_all(folder: &Path) -> Result<(), String> {
    if platform_store().is_none() {
        return Ok(());
    }
    let mut outcome = Ok(());
    for kind in CredentialKind::ALL {
        let marker = marker(folder, kind);
        let written = write_marker(&marker);
        pending_clear().mark(kind, marker);
        let cleared = match available(kind) {
            Some(store) => pending_clear()
                .finish(kind, store)
                .map_err(|error| error.to_string()),
            None => written.map_err(|error| {
                format!("could not mark {} to be forgotten: {error}", kind.name())
            }),
        };
        outcome = outcome.and(cleared);
    }
    outcome
}

/// Finish the pending clear of each kind that has a store this run.
fn finish_available() -> Result<(), CredentialError> {
    let mut outcome = Ok(());
    for kind in CredentialKind::ALL {
        if let Some(store) = available(kind) {
            outcome = outcome.and(pending_clear().finish(kind, store));
        }
    }
    outcome
}

/// Remove every credential of `kind` from `store`. A listing that fails is
/// an error like a removal that fails: a clear is done only once nothing is
/// left.
fn forget_kind(store: &dyn CredentialStore, kind: CredentialKind) -> Result<(), CredentialError> {
    let mut outcome = Ok(());
    for name in store.names(kind)? {
        outcome = outcome.and(store.remove(kind, &name));
    }
    outcome
}

fn write_marker(marker: &Path) -> io::Result<()> {
    if let Some(parent) = marker.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(marker, b"")
}

/// The kinds whose clear is not done, each with the mark that says so.
struct PendingClear {
    pending: Mutex<Vec<(CredentialKind, PathBuf)>>,
}

impl PendingClear {
    const fn new() -> Self {
        Self {
            pending: Mutex::new(Vec::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Vec<(CredentialKind, PathBuf)>> {
        self.pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// `kind`'s clear is pending, marked at `marker`.
    fn mark(&self, kind: CredentialKind, marker: PathBuf) {
        let mut pending = self.lock();
        pending.retain(|(marked, _)| *marked != kind);
        pending.push((kind, marker));
    }

    /// Finish `kind`'s clear in `store`, if it is pending: `Ok` once the
    /// store holds none of `kind` and its mark is gone.
    fn finish(
        &self,
        kind: CredentialKind,
        store: &dyn CredentialStore,
    ) -> Result<(), CredentialError> {
        let mut pending = self.lock();
        let Some(place) = pending.iter().position(|(marked, _)| *marked == kind) else {
            return Ok(());
        };
        forget_kind(store, kind)?;
        match fs::remove_file(&pending[place].1) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            // A mark left would clear again at the next start, taking what
            // this run keeps: the clear stays pending until it goes.
            Err(_) => return Err(CredentialError::ClearPending),
        }
        pending.remove(place);
        Ok(())
    }
}

fn pending_clear() -> &'static PendingClear {
    #[cfg(test)]
    {
        testing::pending_clear()
    }
    #[cfg(not(test))]
    {
        static CLEAR: PendingClear = PendingClear::new();
        &CLEAR
    }
}

/// The store while a fresh install's clear is not done: it refuses every ask.
struct NotYetCleared;

impl CredentialStore for NotYetCleared {
    fn read(&self, _: CredentialKind, _: &str) -> Result<Option<Vec<u8>>, CredentialError> {
        Err(CredentialError::ClearPending)
    }

    fn write(&self, _: CredentialKind, _: &str, _: &[u8]) -> Result<(), CredentialError> {
        Err(CredentialError::ClearPending)
    }

    fn remove(&self, _: CredentialKind, _: &str) -> Result<(), CredentialError> {
        Err(CredentialError::ClearPending)
    }

    fn names(&self, _: CredentialKind) -> Result<Vec<String>, CredentialError> {
        Err(CredentialError::ClearPending)
    }
}

#[cfg(target_os = "ios")]
mod keychain {
    use super::{CredentialError, CredentialKind, CredentialStore};
    use core_foundation::array::CFArray;
    use core_foundation::base::{CFType, CFTypeRef, OSStatus, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::data::CFData;
    use core_foundation::dictionary::CFDictionary;
    use core_foundation::string::{CFString, CFStringRef};
    use core_foundation_sys::dictionary::CFDictionaryRef;
    use std::ffi::c_void;
    use std::ptr;

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: CFStringRef;
        static kSecClassGenericPassword: CFStringRef;
        static kSecAttrService: CFStringRef;
        static kSecAttrAccount: CFStringRef;
        static kSecAttrAccessGroup: CFStringRef;
        static kSecAttrAccessible: CFStringRef;
        static kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly: CFStringRef;
        static kSecAttrSynchronizable: CFStringRef;
        static kSecValueData: CFStringRef;
        static kSecReturnData: CFStringRef;
        static kSecReturnAttributes: CFStringRef;
        static kSecMatchLimit: CFStringRef;
        static kSecMatchLimitOne: CFStringRef;
        static kSecMatchLimitAll: CFStringRef;

        fn SecItemAdd(attributes: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemCopyMatching(query: CFDictionaryRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemUpdate(query: CFDictionaryRef, attributes: CFDictionaryRef) -> OSStatus;
        fn SecItemDelete(query: CFDictionaryRef) -> OSStatus;
    }

    const SUCCESS: OSStatus = 0;
    const ITEM_NOT_FOUND: OSStatus = -25300;
    /// errSecInteractionNotAllowed: before the first unlock since start.
    const INTERACTION_NOT_ALLOWED: OSStatus = -25308;
    /// errSecMissingEntitlement: no access to the item's access group.
    const MISSING_ENTITLEMENT: OSStatus = -34018;
    /// errSecNotAvailable: no keychain is available.
    const NOT_AVAILABLE: OSStatus = -25291;

    fn refusal(status: OSStatus) -> CredentialError {
        match status {
            INTERACTION_NOT_ALLOWED => CredentialError::Locked,
            MISSING_ENTITLEMENT | NOT_AVAILABLE => CredentialError::Unavailable(status),
            status => CredentialError::Refused(status),
        }
    }

    pub struct Keychain;

    /// A framework constant as a CFString.
    fn key(constant: CFStringRef) -> CFString {
        // SAFETY: Security's constants are valid CFStrings for the process
        // lifetime; the get rule takes no ownership.
        unsafe { CFString::wrap_under_get_rule(constant) }
    }

    /// The query that names one kind's items, and one item with `name`.
    fn query(kind: CredentialKind, name: Option<&str>) -> Vec<(CFString, CFType)> {
        // SAFETY: reads of Security's constant statics.
        let (class, generic, service, account, group, synchronizable) = unsafe {
            (
                key(kSecClass),
                key(kSecClassGenericPassword),
                key(kSecAttrService),
                key(kSecAttrAccount),
                key(kSecAttrAccessGroup),
                key(kSecAttrSynchronizable),
            )
        };
        let service_name = match kind {
            CredentialKind::ComputerToken => "dev.hebbian.ide.mobile.computer-token",
            CredentialKind::SshKey => "dev.hebbian.ide.mobile.ssh-key",
        };
        let mut pairs = vec![
            (class, generic.as_CFType()),
            (service, CFString::new(service_name).as_CFType()),
            (synchronizable, CFBoolean::false_value().as_CFType()),
        ];
        if kind == CredentialKind::ComputerToken {
            // The App Group the app and its notification service extension
            // share ([`crate::shared_config::app_group`]), as a keychain
            // access group.
            let shared = crate::shared_config::app_group();
            pairs.push((group, CFString::new(shared).as_CFType()));
        }
        if let Some(name) = name {
            pairs.push((account, CFString::new(name).as_CFType()));
        }
        pairs
    }

    fn dictionary(pairs: Vec<(CFString, CFType)>) -> CFDictionary<CFString, CFType> {
        CFDictionary::from_CFType_pairs(&pairs)
    }

    fn copy_matching(pairs: Vec<(CFString, CFType)>) -> Result<Option<CFType>, CredentialError> {
        let query = dictionary(pairs);
        let mut result: CFTypeRef = ptr::null();
        // SAFETY: the query is a live dictionary; on success the result is
        // returned under the create rule and owned by the CFType below.
        let status = unsafe { SecItemCopyMatching(query.as_concrete_TypeRef(), &mut result) };
        match status {
            SUCCESS if !result.is_null() => {
                Ok(Some(unsafe { CFType::wrap_under_create_rule(result) }))
            }
            SUCCESS | ITEM_NOT_FOUND => Ok(None),
            status => Err(refusal(status)),
        }
    }

    impl CredentialStore for Keychain {
        fn read(
            &self,
            kind: CredentialKind,
            name: &str,
        ) -> Result<Option<Vec<u8>>, CredentialError> {
            let mut pairs = query(kind, Some(name));
            // SAFETY: reads of Security's constant statics.
            unsafe {
                pairs.push((key(kSecReturnData), CFBoolean::true_value().as_CFType()));
                pairs.push((key(kSecMatchLimit), key(kSecMatchLimitOne).as_CFType()));
            }
            let Some(found) = copy_matching(pairs)? else {
                return Ok(None);
            };
            let data = found
                .downcast::<CFData>()
                .ok_or(CredentialError::NotReadBack)?;
            Ok(Some(data.bytes().to_vec()))
        }

        fn write(
            &self,
            kind: CredentialKind,
            name: &str,
            value: &[u8],
        ) -> Result<(), CredentialError> {
            // SAFETY: reads of Security's constant statics.
            let (data, accessible, this_device) = unsafe {
                (
                    key(kSecValueData),
                    key(kSecAttrAccessible),
                    key(kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly),
                )
            };
            let bytes = CFData::from_buffer(value);
            let changes = dictionary(vec![
                (data.clone(), bytes.as_CFType()),
                (accessible.clone(), this_device.as_CFType()),
            ]);
            let existing = dictionary(query(kind, Some(name)));
            // SAFETY: both dictionaries are live for the call.
            let updated = unsafe {
                SecItemUpdate(
                    existing.as_concrete_TypeRef(),
                    changes.as_concrete_TypeRef(),
                )
            };
            if updated == SUCCESS {
                return Ok(());
            }
            if updated != ITEM_NOT_FOUND {
                return Err(refusal(updated));
            }
            let mut pairs = query(kind, Some(name));
            pairs.push((data, bytes.as_CFType()));
            pairs.push((accessible, this_device.as_CFType()));
            let attributes = dictionary(pairs);
            // SAFETY: the attributes are live; no result is asked for.
            match unsafe { SecItemAdd(attributes.as_concrete_TypeRef(), ptr::null_mut()) } {
                SUCCESS => Ok(()),
                status => Err(refusal(status)),
            }
        }

        fn remove(&self, kind: CredentialKind, name: &str) -> Result<(), CredentialError> {
            let query = dictionary(query(kind, Some(name)));
            // SAFETY: the query is live for the call.
            match unsafe { SecItemDelete(query.as_concrete_TypeRef()) } {
                SUCCESS | ITEM_NOT_FOUND => Ok(()),
                status => Err(refusal(status)),
            }
        }

        fn names(&self, kind: CredentialKind) -> Result<Vec<String>, CredentialError> {
            let mut pairs = query(kind, None);
            // SAFETY: reads of Security's constant statics.
            let account = unsafe {
                pairs.push((
                    key(kSecReturnAttributes),
                    CFBoolean::true_value().as_CFType(),
                ));
                pairs.push((key(kSecMatchLimit), key(kSecMatchLimitAll).as_CFType()));
                key(kSecAttrAccount)
            };
            let Some(found) = copy_matching(pairs)? else {
                return Ok(Vec::new());
            };
            let items = found
                .downcast::<CFArray>()
                .ok_or(CredentialError::NotReadBack)?;
            let mut names = Vec::new();
            for item in items.iter() {
                // SAFETY: an array's items are live CF objects while it is;
                // the get rule takes no ownership.
                let item = unsafe { CFType::wrap_under_get_rule(*item as CFTypeRef) };
                let Some(attributes) = item.downcast::<CFDictionary>() else {
                    continue;
                };
                let Some(value) = attributes.find(account.as_concrete_TypeRef() as *const c_void)
                else {
                    continue;
                };
                // SAFETY: as above, for the dictionary's value.
                let value = unsafe { CFType::wrap_under_get_rule(*value as CFTypeRef) };
                if let Some(name) = value.downcast::<CFString>() {
                    names.push(name.to_string());
                }
            }
            Ok(names)
        }
    }
}

/// A test's own platform store, and its own pending clear, for this thread.
#[cfg(test)]
pub mod testing {
    use super::{CredentialKind, CredentialStore, PendingClear};
    use std::cell::Cell;

    thread_local! {
        static STORE: Cell<Option<&'static dyn CredentialStore>> = const { Cell::new(None) };
        static CLEAR: &'static PendingClear = Box::leak(Box::new(PendingClear::new()));
        static DECIDED: Cell<[Option<bool>; 2]> = const { Cell::new([None; 2]) };
    }

    pub fn current() -> Option<&'static dyn CredentialStore> {
        STORE.with(Cell::get)
    }

    /// The ask at start's answer, kept for this thread's run as a run keeps
    /// it.
    pub(super) fn decided(kind: CredentialKind, ask: impl FnOnce() -> bool) -> bool {
        let mut decided = DECIDED.with(Cell::get);
        let answer = *decided[kind.place()].get_or_insert_with(ask);
        DECIDED.with(|cell| cell.set(decided));
        answer
    }

    pub(super) fn pending_clear() -> &'static PendingClear {
        CLEAR.with(|clear| *clear)
    }

    /// Use `store` as this thread's platform store until the guard drops.
    pub fn use_store(store: &'static dyn CredentialStore) -> Guard {
        STORE.with(|current| current.set(Some(store)));
        Guard
    }

    pub struct Guard;

    impl Drop for Guard {
        fn drop(&mut self) {
            STORE.with(|current| current.set(None));
            DECIDED.with(|decided| decided.set([None; 2]));
            pending_clear().lock().clear();
        }
    }
}

/// A store in memory for tests, which can be told to fail.
#[cfg(test)]
pub mod memory {
    use super::{CredentialError, CredentialKind, CredentialStore};
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// A refusal that is not "no store here" (errSecInternalComponent).
    pub const REFUSED: CredentialError = CredentialError::Refused(-26276);

    #[derive(Default)]
    pub struct MemoryStore {
        pub items: Mutex<HashMap<(CredentialKind, String), Vec<u8>>>,
        /// Every write is refused.
        pub refuse_writes: Mutex<bool>,
        /// A write keeps other bytes than it was given.
        pub corrupt_writes: Mutex<bool>,
        /// Every read is refused, though the store is there.
        pub refuse_reads: Mutex<bool>,
        /// Every removal is refused, though the store is there.
        pub refuse_removes: Mutex<bool>,
        /// Every listing is refused, though the store is there.
        pub refuse_listing: Mutex<bool>,
        /// Everything says there is no store for this app here.
        pub unavailable: Mutex<bool>,
        /// Everything waits for the first unlock.
        pub locked: Mutex<bool>,
        /// How many writes were asked for.
        pub writes: Mutex<usize>,
    }

    impl MemoryStore {
        fn fault(&self) -> Option<CredentialError> {
            if *self.locked.lock().unwrap() {
                Some(CredentialError::Locked)
            } else if *self.unavailable.lock().unwrap() {
                Some(CredentialError::Unavailable(-34018))
            } else {
                None
            }
        }
    }

    impl CredentialStore for MemoryStore {
        fn read(
            &self,
            kind: CredentialKind,
            name: &str,
        ) -> Result<Option<Vec<u8>>, CredentialError> {
            if let Some(fault) = self.fault() {
                return Err(fault);
            }
            if *self.refuse_reads.lock().unwrap() {
                return Err(REFUSED);
            }
            Ok(self
                .items
                .lock()
                .unwrap()
                .get(&(kind, name.to_string()))
                .cloned())
        }

        fn write(
            &self,
            kind: CredentialKind,
            name: &str,
            value: &[u8],
        ) -> Result<(), CredentialError> {
            *self.writes.lock().unwrap() += 1;
            if let Some(fault) = self.fault() {
                return Err(fault);
            }
            if *self.refuse_writes.lock().unwrap() {
                return Err(REFUSED);
            }
            let mut kept = value.to_vec();
            if *self.corrupt_writes.lock().unwrap() {
                kept.push(0);
            }
            self.items
                .lock()
                .unwrap()
                .insert((kind, name.to_string()), kept);
            Ok(())
        }

        fn remove(&self, kind: CredentialKind, name: &str) -> Result<(), CredentialError> {
            if let Some(fault) = self.fault() {
                return Err(fault);
            }
            if *self.refuse_removes.lock().unwrap() {
                return Err(REFUSED);
            }
            self.items.lock().unwrap().remove(&(kind, name.to_string()));
            Ok(())
        }

        fn names(&self, kind: CredentialKind) -> Result<Vec<String>, CredentialError> {
            if let Some(fault) = self.fault() {
                return Err(fault);
            }
            if *self.refuse_listing.lock().unwrap() {
                return Err(REFUSED);
            }
            let mut names: Vec<String> = self
                .items
                .lock()
                .unwrap()
                .keys()
                .filter(|(item, _)| *item == kind)
                .map(|(_, name)| name.clone())
                .collect();
            names.sort();
            Ok(names)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::memory::MemoryStore;
    use super::*;

    #[test]
    fn keeps_only_what_reads_back_the_same() {
        let store = MemoryStore::default();
        keep(&store, CredentialKind::ComputerToken, "a", b"token").unwrap();
        assert_eq!(
            store.read(CredentialKind::ComputerToken, "a").unwrap(),
            Some(b"token".to_vec())
        );
        *store.corrupt_writes.lock().unwrap() = true;
        assert_eq!(
            keep(&store, CredentialKind::ComputerToken, "b", b"token"),
            Err(CredentialError::NotReadBack)
        );
        *store.refuse_writes.lock().unwrap() = true;
        assert_eq!(
            keep(&store, CredentialKind::ComputerToken, "c", b"token"),
            Err(memory::REFUSED)
        );
    }

    fn store() -> &'static MemoryStore {
        Box::leak(Box::default())
    }

    fn holding_both(store: &MemoryStore) {
        keep(store, CredentialKind::ComputerToken, "a", b"token").unwrap();
        keep(
            store,
            CredentialKind::SshKey,
            "pairing-identity.key",
            b"key",
        )
        .unwrap();
    }

    fn held(store: &MemoryStore) -> usize {
        store.items.lock().unwrap().len()
    }

    fn marks(folder: &Path) -> Vec<String> {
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

    #[test]
    fn forgetting_removes_every_kind_and_leaves_no_mark() {
        let folder = tempfile::tempdir().unwrap();
        let credentials = store();
        holding_both(credentials);
        let _store = testing::use_store(credentials);
        forget_all(folder.path()).unwrap();
        assert_eq!(held(credentials), 0);
        assert_eq!(marks(folder.path()), Vec::<String>::new());
    }

    #[test]
    fn a_forget_not_done_keeps_the_store_closed_until_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let credentials = store();
        holding_both(credentials);
        let _store = testing::use_store(credentials);
        *credentials.refuse_listing.lock().unwrap() = true;
        assert!(forget_all(folder.path()).is_err());
        *credentials.refuse_listing.lock().unwrap() = false;
        *credentials.refuse_removes.lock().unwrap() = true;
        let closed = platform(CredentialKind::SshKey).unwrap();
        assert_eq!(
            closed.read(CredentialKind::SshKey, "pairing-identity.key"),
            Err(CredentialError::ClearPending)
        );
        assert_eq!(held(credentials), 2);
        assert_eq!(marks(folder.path()).len(), 2);

        // The next ask finishes it first.
        *credentials.refuse_removes.lock().unwrap() = false;
        let open = platform(CredentialKind::SshKey).unwrap();
        assert_eq!(
            open.read(CredentialKind::SshKey, "pairing-identity.key"),
            Ok(None)
        );
        assert_eq!(
            marks(folder.path()),
            [format!("{CLEAR_PENDING_PREFIX}computer-token")]
        );
    }

    #[test]
    fn the_ask_at_start_decides_for_the_whole_run() {
        let credentials = store();
        let _store = testing::use_store(credentials);
        // A store that is there but refuses, or is locked, is a store.
        *credentials.refuse_reads.lock().unwrap() = true;
        assert!(platform(CredentialKind::SshKey).is_some());
        // Once decided, "not available" is an error like any other.
        *credentials.unavailable.lock().unwrap() = true;
        let store = platform(CredentialKind::SshKey).expect("decided at start");
        assert_eq!(
            store.read(CredentialKind::SshKey, "pairing-identity.key"),
            Err(CredentialError::Unavailable(-34018))
        );
    }

    #[test]
    fn a_store_not_available_at_start_is_files_only_for_the_run() {
        let folder = tempfile::tempdir().unwrap();
        let credentials = store();
        holding_both(credentials);
        *credentials.unavailable.lock().unwrap() = true;
        let _store = testing::use_store(credentials);
        assert!(platform(CredentialKind::SshKey).is_none());
        assert!(none_now(CredentialKind::SshKey));
        // A reset has nothing it can remove there now, and marks it instead.
        assert_eq!(forget_all(folder.path()), Ok(()));
        assert_eq!(marks(folder.path()).len(), 2);
        // Back again: no longer none, though this run still works from files.
        *credentials.unavailable.lock().unwrap() = false;
        assert!(!none_now(CredentialKind::SshKey));
        assert!(platform(CredentialKind::SshKey).is_none());

        // The next run clears what it kept before it is asked.
        drop(_store);
        let _store = testing::use_store(credentials);
        assert_eq!(start_clear(folder.path(), false), Ok(()));
        assert_eq!(held(credentials), 0);
        assert_eq!(marks(folder.path()), Vec::<String>::new());
    }

    #[test]
    fn a_fresh_install_clears_what_an_earlier_one_left_before_the_store_is_asked() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("config");
        let credentials = store();
        holding_both(credentials);
        let _store = testing::use_store(credentials);

        // Locked at the first start: the clear waits, and so does every ask.
        *credentials.locked.lock().unwrap() = true;
        assert!(start_clear(&config, true).is_err());
        assert_eq!(marks(&config).len(), 2);
        *credentials.locked.lock().unwrap() = false;
        *credentials.refuse_removes.lock().unwrap() = true;
        let waiting = platform(CredentialKind::SshKey).unwrap();
        assert_eq!(
            waiting.write(CredentialKind::SshKey, "new.key", b"key"),
            Err(CredentialError::ClearPending)
        );

        // The next start finds the marks and finishes before any ask.
        drop(_store);
        let _store = testing::use_store(credentials);
        *credentials.refuse_removes.lock().unwrap() = false;
        assert_eq!(start_clear(&config, false), Ok(()));
        assert_eq!(marks(&config), Vec::<String>::new());
        assert_eq!(held(credentials), 0);
        let store = platform(CredentialKind::SshKey).unwrap();
        store
            .write(CredentialKind::SshKey, "new.key", b"key")
            .unwrap();
        assert_eq!(start_clear(&config, false), Ok(()));
        assert_eq!(held(credentials), 1);
    }

    #[test]
    fn a_fresh_start_marks_the_clear_though_the_store_is_not_available_yet() {
        let folder = tempfile::tempdir().unwrap();
        let credentials = store();
        holding_both(credentials);
        *credentials.unavailable.lock().unwrap() = true;
        let _store = testing::use_store(credentials);
        assert_eq!(start_clear(folder.path(), true), Ok(()));
        assert_eq!(marks(folder.path()).len(), 2);

        drop(_store);
        *credentials.unavailable.lock().unwrap() = false;
        let _store = testing::use_store(credentials);
        assert_eq!(start_clear(folder.path(), false), Ok(()));
        assert_eq!(held(credentials), 0);
    }

    #[test]
    fn an_upgrade_never_clears() {
        let folder = tempfile::tempdir().unwrap();
        let credentials = store();
        holding_both(credentials);
        let _store = testing::use_store(credentials);
        assert_eq!(start_clear(folder.path(), false), Ok(()));
        assert_eq!(marks(folder.path()), Vec::<String>::new());
        assert_eq!(held(credentials), 2);
    }

    #[test]
    fn a_platform_without_a_store_marks_nothing() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(start_clear(folder.path(), true), Ok(()));
        assert_eq!(forget_all(folder.path()), Ok(()));
        assert_eq!(marks(folder.path()), Vec::<String>::new());
        assert!(none_now(CredentialKind::SshKey));
    }
}
