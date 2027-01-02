//! Team keys and seals in the signed app's data-protection keychain.
//! Every operation selects the same service, access group and sync policy.

use std::ptr;

use core_foundation::array::{CFArray, CFArrayRef};
use core_foundation::base::{CFType, CFTypeRef, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::string::{CFString, CFStringRef};
use security_framework_sys::access_control::kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly;
use security_framework_sys::item::{
    kSecAttrAccessGroup, kSecAttrAccount, kSecAttrService, kSecAttrSynchronizable, kSecClass,
    kSecClassGenericPassword, kSecMatchLimit, kSecMatchLimitAll, kSecReturnAttributes,
    kSecReturnData, kSecUseDataProtectionKeychain, kSecValueData,
};
use security_framework_sys::keychain_item::{SecItemAdd, SecItemCopyMatching, SecItemDelete};

use super::{KeystoreError, ACCESS_GROUP, SERVICE};
use security_framework_sys::base::{
    errSecDuplicateItem as DUPLICATE_ITEM, errSecItemNotFound as ITEM_NOT_FOUND,
};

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
fn query(account: Option<&str>) -> Query {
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
fn add_attributes(name: &str, secret: &[u8]) -> Query {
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
        let attributes: CFDictionary<CFString, CFType> =
            unsafe { CFDictionary::wrap_under_get_rule(item.as_CFTypeRef() as CFDictionaryRef) };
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

/// Whether the running app holds the app's keychain access group. The
/// system stops a release at launch that claims the group without a
/// profile granting it, so a running app that claims it holds it. A
/// release signed without the profile, or with the switch off, doesn't
/// claim it, and keeps today's login keychain.
pub(super) fn holds_access_group() -> Result<bool, KeystoreError> {
    entitlement::access_groups().map(|groups| groups.iter().any(|group| group == ACCESS_GROUP))
}

/// The running process's own entitlements, as the system checked them.
mod entitlement {
    use super::KeystoreError;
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
            error: *mut CFTypeRef,
        ) -> CFTypeRef;
    }

    pub(super) fn access_groups() -> Result<Vec<String>, KeystoreError> {
        // Both calls hand over what they return.
        let task = unsafe { SecTaskCreateFromSelf(ptr::null()) };
        if task.is_null() {
            return Err(KeystoreError::Unavailable);
        }
        let task = unsafe { CFType::wrap_under_create_rule(task) };
        let entitlement = CFString::new("keychain-access-groups");
        let mut error: CFTypeRef = ptr::null();
        let value = unsafe {
            SecTaskCopyValueForEntitlement(
                task.as_CFTypeRef(),
                entitlement.as_concrete_TypeRef(),
                &mut error,
            )
        };
        // Missing entitlements return null without a CFError. An error
        // means the store is unknown, even on a bound release.
        if !error.is_null() {
            drop(unsafe { CFType::wrap_under_create_rule(error) });
            return Err(KeystoreError::Unavailable);
        }
        let value = (!value.is_null()).then(|| unsafe { CFType::wrap_under_create_rule(value) });
        groups(value)
    }

    pub(super) fn groups(value: Option<CFType>) -> Result<Vec<String>, KeystoreError> {
        let Some(value) = value else {
            return Ok(Vec::new());
        };
        if !value.instance_of::<CFArray>() {
            return Err(KeystoreError::Unavailable);
        }
        // An array, checked above.
        let groups: CFArray<CFType> =
            unsafe { CFArray::wrap_under_get_rule(value.as_CFTypeRef() as CFArrayRef) };
        groups
            .iter()
            .map(|group| {
                group
                    .downcast::<CFString>()
                    .map(|group| group.to_string())
                    .ok_or(KeystoreError::Unavailable)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test build holds no access group, as a release signed without
    /// the profile doesn't. Were it given the protected store anyway,
    /// the system would refuse it every call, so it keeps nothing and
    /// finds nothing there. Nothing is written: the add is refused too.
    #[test]
    fn a_build_without_the_access_group_keeps_nothing() {
        assert_eq!(holds_access_group(), Ok(false));
        let name = format!("test.{}.{}", std::process::id(), line!());
        // Verify the destination before attempting an operation that must be refused.
        let sent = CFDictionary::from_CFType_pairs(&add_attributes(&name, b"x"));
        let named = |key: &str| sent.find(CFString::new(key)).is_some();
        assert!(named("nleg") && named("agrp"), "the add must name both");
        assert_eq!(add(&name, b"x"), Err(KeystoreError::Unavailable));
        assert_eq!(read(&name), Err(KeystoreError::Unavailable));
        assert_eq!(delete(&name), Err(KeystoreError::Unavailable));
        assert_eq!(names("test."), Err(KeystoreError::Unavailable));
    }

    #[test]
    fn an_unreadable_entitlement_is_not_a_missing_group() {
        assert_eq!(entitlement::groups(None), Ok(Vec::new()));
        let invalid = CFString::new(ACCESS_GROUP).into_CFType();
        assert_eq!(
            entitlement::groups(Some(invalid)),
            Err(KeystoreError::Unavailable)
        );
    }

    /// What an add names, read back from the dictionary it sends: the
    /// app's group of the data-protection keychain, no sync, and
    /// readable from the first unlock on this Mac only.
    #[test]
    fn a_protected_item_is_the_app_s_and_this_mac_s_alone() {
        let attributes = add_attributes("name", b"seed");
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
        assert_eq!(query(Some("name")).len() + 2, attributes.len());
        let _ = sent.as_concrete_TypeRef();
    }
}
