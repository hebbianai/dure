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
//! install of the app left in the Keychain ([`forget_all`]), since the
//! Keychain outlives deleting the app.
//!
//! Elsewhere there is no credential store here yet: the files in the
//! configuration folder hold them, kept out of device backups
//! ([`crate::device_backup`]).
//!
//! The stores move what an older build left in files at the first start with
//! a credential store, and a credential leaves its file only after the store
//! reads back the same bytes ([`keep`]). Whatever fails, the file keeps it.

use std::fmt;

/// What a credential is, which also decides who may read it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum CredentialKind {
    /// A paired computer's token for this phone, by the computer's id.
    ComputerToken,
    /// An SSH private key, by its file name in the identities folder.
    SshKey,
}

#[derive(Debug, Eq, PartialEq)]
pub enum CredentialError {
    /// The phone is locked and has not been unlocked since it started: the
    /// store holds the credential but cannot give it yet.
    Locked,
    /// The platform refused, with its status code: the store is not usable
    /// here, and the files hold the credentials instead.
    Refused(i32),
    /// The store gave back something other than the bytes it was given.
    NotReadBack,
}

impl fmt::Display for CredentialError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Locked => {
                formatter.write_str("the keychain is locked until the phone is unlocked")
            }
            Self::Refused(status) => write!(formatter, "the keychain refused ({status})"),
            Self::NotReadBack => {
                formatter.write_str("the keychain did not give the credential back")
            }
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

/// Remove every credential of every kind: the phone forgets, or a fresh
/// install clears what an earlier one left. Each is tried; the first failure
/// is returned.
pub fn forget_all(store: &dyn CredentialStore) -> Result<(), CredentialError> {
    let mut outcome = Ok(());
    for kind in [CredentialKind::ComputerToken, CredentialKind::SshKey] {
        let names = match store.names(kind) {
            Ok(names) => names,
            Err(error) => {
                outcome = outcome.and(Err(error));
                continue;
            }
        };
        for name in names {
            outcome = outcome.and(store.remove(kind, &name));
        }
    }
    outcome
}

/// This platform's credential store, where it has one.
pub fn platform() -> Option<&'static dyn CredentialStore> {
    #[cfg(test)]
    if let Some(store) = testing::current() {
        return Some(store);
    }
    #[cfg(target_os = "ios")]
    {
        Some(&keychain::Keychain)
    }
    #[cfg(not(target_os = "ios"))]
    {
        None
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

    fn refusal(status: OSStatus) -> CredentialError {
        if status == INTERACTION_NOT_ALLOWED {
            CredentialError::Locked
        } else {
            CredentialError::Refused(status)
        }
    }

    /// The App Group the app and its notification service extension share
    /// ([`crate::shared_config::APP_GROUP`]), used as a keychain access group.
    const SHARED_GROUP: &str = crate::shared_config::APP_GROUP;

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
            pairs.push((group, CFString::new(SHARED_GROUP).as_CFType()));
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

/// A test's own platform store, for this thread.
#[cfg(test)]
pub mod testing {
    use super::CredentialStore;
    use std::cell::Cell;

    thread_local! {
        static STORE: Cell<Option<&'static dyn CredentialStore>> = const { Cell::new(None) };
    }

    pub fn current() -> Option<&'static dyn CredentialStore> {
        STORE.with(Cell::get)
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
        }
    }
}

/// A store in memory for tests, which can be told to fail.
#[cfg(test)]
pub mod memory {
    use super::{CredentialError, CredentialKind, CredentialStore};
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct MemoryStore {
        pub items: Mutex<HashMap<(CredentialKind, String), Vec<u8>>>,
        /// Every write is refused.
        pub refuse_writes: Mutex<bool>,
        /// A write keeps other bytes than it was given.
        pub corrupt_writes: Mutex<bool>,
        /// Everything is refused: a store not usable here.
        pub refuse_everything: Mutex<bool>,
        /// Everything waits for the first unlock.
        pub locked: Mutex<bool>,
        /// How many writes were asked for.
        pub writes: Mutex<usize>,
    }

    impl MemoryStore {
        fn fault(&self) -> Option<CredentialError> {
            if *self.locked.lock().unwrap() {
                Some(CredentialError::Locked)
            } else if *self.refuse_everything.lock().unwrap() {
                Some(CredentialError::Refused(-34018))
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
                return Err(CredentialError::Refused(-34018));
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
            self.items.lock().unwrap().remove(&(kind, name.to_string()));
            Ok(())
        }

        fn names(&self, kind: CredentialKind) -> Result<Vec<String>, CredentialError> {
            if let Some(fault) = self.fault() {
                return Err(fault);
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
            Err(CredentialError::Refused(-34018))
        );
    }

    #[test]
    fn forgetting_removes_every_kind() {
        let store = MemoryStore::default();
        keep(&store, CredentialKind::ComputerToken, "a", b"token").unwrap();
        keep(
            &store,
            CredentialKind::SshKey,
            "pairing-identity.key",
            b"key",
        )
        .unwrap();
        forget_all(&store).unwrap();
        assert!(store.items.lock().unwrap().is_empty());
    }
}
