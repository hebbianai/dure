//! Which program a running process or a bundle on disk is, by its macOS code
//! signature. A process is named by its audit token, never by its pid, which
//! a later process can have.
#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::path::Path;

use core_foundation::base::{CFType, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::number::CFNumber;
use core_foundation::string::{CFString, CFStringRef};
use core_foundation::url::CFURL;
pub use security_framework::os::macos::code_signing::SecRequirement;
use security_framework::os::macos::code_signing::{Flags, GuestAttributes, SecCode, SecStaticCode};

pub type AuditToken = [u32; 8];

/// The code requirement of what Dure's team released: Developer ID and this
/// team, and with an identifier only that one program.
#[macro_export]
macro_rules! released {
    () => {
        concat!(
            "anchor apple generic",
            " and certificate 1[field.1.2.840.113635.100.6.2.6]",
            " and certificate leaf[field.1.2.840.113635.100.6.1.13]",
            " and certificate leaf[subject.OU] = \"8L5WFHS4F9\"",
        )
    };
    ($identifier:literal) => {
        concat!("identifier \"", $identifier, "\" and ", $crate::released!())
    };
}

/// What every release of the app has and the session starter doesn't: a version
/// from 0.1 on. The starter carries the app's identifier with a version below.
#[macro_export]
macro_rules! release_version {
    () => {
        "info[CFBundleShortVersionString] >= \"0.1\""
    };
}

/// The code requirement of the released app alone.
#[macro_export]
macro_rules! released_app {
    () => {
        concat!(
            $crate::released!("io.hebbian.ade"),
            " and ",
            $crate::release_version!()
        )
    };
}

/// What identifies the session starter apart from the main app: a version below
/// every release (`< "0.1"`), build version `"0"`, executable `"Dure"`, and
/// background-only `LSUIElement`.
#[macro_export]
macro_rules! starter_metadata {
    () => {
        concat!(
            "info[CFBundleShortVersionString] < \"0.1\"",
            " and info[CFBundleVersion] = \"0\"",
            " and info[CFBundleExecutable] = \"Dure\"",
            " and info[LSUIElement] exists",
        )
    };
}

/// The code requirement of the released session starter alone.
#[macro_export]
macro_rules! released_starter {
    () => {
        concat!(
            $crate::released!("io.hebbian.ade"),
            " and ",
            $crate::starter_metadata!(),
        )
    };
}

/// `kSecCSDynamicInformation`: what the kernel holds about a running process.
const DYNAMIC_INFORMATION: u32 = 1 << 3;
/// `CS_VALID`, `CS_RUNTIME` and `CS_DEBUGGED` of the kernel's status flags.
const VALID: i64 = 0x0000_0001;
const RUNTIME: i64 = 0x0001_0000;
const DEBUGGED: i64 = 0x1000_0000;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecCodeInfoEntitlements: CFStringRef;
    static kSecCodeInfoEntitlementsDict: CFStringRef;
    static kSecCodeInfoIdentifier: CFStringRef;
    static kSecCodeInfoStatus: CFStringRef;
    static kSecCodeInfoUnique: CFStringRef;
    fn SecCodeCopySigningInformation(
        code: *const c_void,
        flags: u32,
        information: *mut CFDictionaryRef,
    ) -> i32;
}

/// Whether the process `token` names, and no later one with its pid, is
/// signed as `requirement` asks.
pub fn meets(token: &AuditToken, requirement: &SecRequirement) -> bool {
    running(token).is_some_and(|code| code.check_validity(Flags::NONE, requirement).is_ok())
}

/// Whether the process `token` names runs under the hardened runtime and no
/// debugger has touched it, so that the code in it is the code that was
/// signed.
pub fn hardened(token: &AuditToken) -> bool {
    running(token)
        .and_then(|code| information(code.as_CFTypeRef(), DYNAMIC_INFORMATION))
        // SAFETY: Security's constant is a live string for the whole process.
        .and_then(|found| value(&found, unsafe { kSecCodeInfoStatus })?.downcast::<CFNumber>())
        .and_then(|status| status.to_i64())
        .is_some_and(|status| status & RUNTIME != 0 && status & DEBUGGED == 0)
}

/// Whether the running process `token` names satisfies `requirement`, is valid
/// and running under the hardened runtime without a debugger, claims no
/// entitlements, and matches `expected_code_hash` — all checked against one
/// validated `SecCode` handle.
pub fn meets_hardened_without_entitlements(
    token: &AuditToken,
    requirement: &SecRequirement,
    expected_code_hash: &str,
) -> bool {
    running(token).is_some_and(|code| {
        code_meets_hardened_without_entitlements(&code, requirement, Some(expected_code_hash))
    })
}

/// Whether this running process itself satisfies `requirement`, is valid and
/// running under the hardened runtime without a debugger, and claims no
/// entitlements — all checked against one `SecCodeCopySelf` handle.
pub fn self_meets_hardened_without_entitlements(requirement: &SecRequirement) -> bool {
    SecCode::for_self(Flags::NONE)
        .ok()
        .is_some_and(|code| code_meets_hardened_without_entitlements(&code, requirement, None))
}

fn code_meets_hardened_without_entitlements(
    code: &SecCode,
    requirement: &SecRequirement,
    expected_code_hash: Option<&str>,
) -> bool {
    if code.check_validity(Flags::NONE, requirement).is_err() {
        return false;
    }
    let Some(found) = information(code.as_CFTypeRef(), DYNAMIC_INFORMATION) else {
        return false;
    };
    // SAFETY: Security's constant is a live string for the whole process.
    let status_ok = value(&found, unsafe { kSecCodeInfoStatus })
        .and_then(|value| value.downcast::<CFNumber>())
        .and_then(|status| status.to_i64())
        .is_some_and(|status| {
            status & VALID != 0 && status & RUNTIME != 0 && status & DEBUGGED == 0
        });
    let hash_ok =
        expected_code_hash.is_none_or(|expected| code_hash(&found).as_deref() == Some(expected));
    is_signed(&found) && status_ok && entitlements_empty(&found) && hash_ok
}

/// The code hash of the bundle at `path`, in lowercase hex, when every file
/// in it is as it was signed, it meets `requirement`, and it claims no
/// entitlements — checked against one validated `SecStaticCode` handle.
pub fn sealed_code_hash_without_entitlements(
    path: &Path,
    requirement: &SecRequirement,
) -> Option<String> {
    let url = CFURL::from_path(path, true)?;
    let code = SecStaticCode::from_path(&url, Flags::NONE).ok()?;
    let whole = Flags::STRICT_VALIDATE | Flags::CHECK_ALL_ARCHITECTURES | Flags::CHECK_NESTED_CODE;
    code.check_validity(whole, requirement).ok()?;
    let found = information(code.as_CFTypeRef(), 0)?;
    if !is_signed(&found) || !entitlements_empty(&found) {
        return None;
    }
    code_hash(&found)
}

/// The code hash of the bundle at `path`, in lowercase hex, when every file
/// in it is as it was signed and it meets `requirement`.
pub fn sealed_code_hash(path: &Path, requirement: &SecRequirement) -> Option<String> {
    let url = CFURL::from_path(path, true)?;
    let code = SecStaticCode::from_path(&url, Flags::NONE).ok()?;
    let whole = Flags::STRICT_VALIDATE | Flags::CHECK_ALL_ARCHITECTURES | Flags::CHECK_NESTED_CODE;
    code.check_validity(whole, requirement).ok()?;
    let found = information(code.as_CFTypeRef(), 0)?;
    code_hash(&found)
}

fn is_signed(found: &CFDictionary<CFString, CFType>) -> bool {
    // SAFETY: Security's constant is a live string for the whole process.
    value(found, unsafe { kSecCodeInfoIdentifier })
        .and_then(|value| value.downcast::<CFString>())
        .is_some()
}

fn code_hash(found: &CFDictionary<CFString, CFType>) -> Option<String> {
    // SAFETY: Security's constant is a live string for the whole process.
    let hash = value(found, unsafe { kSecCodeInfoUnique })?.downcast::<CFData>()?;
    Some(
        hash.bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

fn entitlements_empty(found: &CFDictionary<CFString, CFType>) -> bool {
    // SAFETY: Security's constants are live strings for the whole process.
    let raw_empty = match value(found, unsafe { kSecCodeInfoEntitlements }) {
        None => true,
        Some(raw) => raw
            .downcast::<CFData>()
            .is_some_and(|bytes| bytes.bytes().is_empty()),
    };
    // SAFETY: as above.
    let dict_empty = match value(found, unsafe { kSecCodeInfoEntitlementsDict }) {
        None => true,
        Some(dict) => dict
            .downcast::<CFDictionary>()
            .is_some_and(|entries| entries.is_empty()),
    };
    raw_empty && dict_empty
}

fn running(token: &AuditToken) -> Option<SecCode> {
    let bytes: Vec<u8> = token.iter().flat_map(|word| word.to_ne_bytes()).collect();
    let token = CFData::from_buffer(&bytes);
    let mut attributes = GuestAttributes::new();
    attributes.set_audit_token(token.as_concrete_TypeRef());
    SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE).ok()
}

fn information(code: *const c_void, flags: u32) -> Option<CFDictionary<CFString, CFType>> {
    let mut found: CFDictionaryRef = std::ptr::null();
    // SAFETY: code is a live code object, and found is writable storage for
    // the one reference the call creates.
    let status = unsafe { SecCodeCopySigningInformation(code, flags, &mut found) };
    (status == 0 && !found.is_null()).then(|| {
        // SAFETY: the call created this reference, and nothing else owns it.
        unsafe { CFDictionary::wrap_under_create_rule(found) }
    })
}

fn value(found: &CFDictionary<CFString, CFType>, key: CFStringRef) -> Option<CFType> {
    // SAFETY: the key is a live string this process doesn't own.
    let key = unsafe { CFString::wrap_under_get_rule(key) };
    found.find(&key).map(|value| value.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_with_one_changed_byte_has_no_hash() {
        let root = tempfile::tempdir().unwrap();
        let app = root.path().join("Sample.app");
        let contents = app.join("Contents");
        std::fs::create_dir_all(contents.join("MacOS")).unwrap();
        std::fs::create_dir_all(contents.join("Resources")).unwrap();
        std::fs::copy("/usr/bin/true", contents.join("MacOS/sample")).unwrap();
        std::fs::write(contents.join("Resources/note"), "one").unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            "<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>sample</string>\
             <key>CFBundleIdentifier</key><string>test.sample</string></dict></plist>",
        )
        .unwrap();
        let signed = std::process::Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&app)
            .status()
            .unwrap();
        assert!(signed.success());
        let sample: SecRequirement = "identifier \"test.sample\"".parse().unwrap();
        let other: SecRequirement = "identifier \"test.other\"".parse().unwrap();
        let hash = sealed_code_hash(&app, &sample).expect("a sealed bundle has a hash");
        assert_eq!(hash.len(), 40);
        assert_eq!(sealed_code_hash(&app, &other), None);
        std::fs::write(contents.join("Resources/note"), "two").unwrap();
        assert_eq!(sealed_code_hash(&app, &sample), None);
    }

    /// The version part of the app's requirement, asked of bundles signed here:
    /// only a release has the rest of it.
    #[test]
    fn the_apps_requirement_leaves_out_a_program_with_its_identifier_and_no_release_version() {
        released_app!().parse::<SecRequirement>().unwrap();
        let ours: SecRequirement =
            concat!("identifier \"io.hebbian.ade\" and ", release_version!())
                .parse()
                .unwrap();
        let root = tempfile::tempdir().unwrap();
        let is_the_app = |name: &str, version: &str| {
            let app = root.path().join(name);
            let contents = app.join("Contents");
            std::fs::create_dir_all(contents.join("MacOS")).unwrap();
            std::fs::copy("/usr/bin/true", contents.join("MacOS/Dure")).unwrap();
            std::fs::write(
                contents.join("Info.plist"),
                format!(
                    "<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>Dure</string>\
                     <key>CFBundleIdentifier</key><string>io.hebbian.ade</string>{version}</dict></plist>"
                ),
            )
            .unwrap();
            let signed = std::process::Command::new("/usr/bin/codesign")
                .args(["--force", "--sign", "-"])
                .arg(&app)
                .status()
                .unwrap();
            assert!(signed.success());
            sealed_code_hash(&app, &ours).is_some()
        };
        let version =
            |value: &str| format!("<key>CFBundleShortVersionString</key><string>{value}</string>");
        assert!(is_the_app("Release.app", &version("0.3.96")));
        assert!(is_the_app("Later.app", &version("1.0.0")));
        assert!(!is_the_app("Sessions.app", &version("0.0.1")));
        assert!(!is_the_app("Unversioned.app", ""));
    }

    #[test]
    fn the_starters_requirement_and_entitlement_check_distinguish_starter_from_app() {
        released_starter!().parse::<SecRequirement>().unwrap();
        let ours: SecRequirement =
            concat!("identifier \"io.hebbian.ade\" and ", starter_metadata!())
                .parse()
                .unwrap();
        let root = tempfile::tempdir().unwrap();
        let entitlements = root.path().join("entitlements.plist");
        std::fs::write(
            &entitlements,
            "<plist version=\"1.0\"><dict><key>com.apple.security.get-task-allow</key><true/></dict></plist>",
        )
        .unwrap();

        let make = |name: &str,
                    executable: &str,
                    short: &str,
                    build: &str,
                    ui_element: bool,
                    with_entitlement: bool| {
            let app = root.path().join(name);
            let contents = app.join("Contents");
            std::fs::create_dir_all(contents.join("MacOS")).unwrap();
            std::fs::copy("/usr/bin/true", contents.join("MacOS").join(executable)).unwrap();
            let extra = if ui_element {
                "<key>LSUIElement</key><true/>"
            } else {
                ""
            };
            std::fs::write(
                contents.join("Info.plist"),
                format!(
                    "<plist version=\"1.0\"><dict>\
                     <key>CFBundleExecutable</key><string>{executable}</string>\
                     <key>CFBundleIdentifier</key><string>io.hebbian.ade</string>\
                     <key>CFBundleShortVersionString</key><string>{short}</string>\
                     <key>CFBundleVersion</key><string>{build}</string>\
                     {extra}</dict></plist>"
                ),
            )
            .unwrap();
            let mut sign = std::process::Command::new("/usr/bin/codesign");
            sign.args(["--force", "--sign", "-"]);
            if with_entitlement {
                sign.arg("--entitlements").arg(&entitlements);
            }
            assert!(sign.arg(&app).status().unwrap().success());
            app
        };

        let starter = make("Starter.app", "Dure", "0.0.1", "0", true, false);
        assert!(sealed_code_hash_without_entitlements(&starter, &ours).is_some());

        let entitled = make("Entitled.app", "Dure", "0.0.1", "0", true, true);
        assert!(sealed_code_hash(&entitled, &ours).is_some());
        assert!(sealed_code_hash_without_entitlements(&entitled, &ours).is_none());

        // Unsigned bundle is rejected even against a permissive requirement.
        let unsigned = root.path().join("Unsigned.app");
        let unsigned_contents = unsigned.join("Contents");
        std::fs::create_dir_all(unsigned_contents.join("MacOS")).unwrap();
        std::fs::copy("/usr/bin/true", unsigned_contents.join("MacOS/Dure")).unwrap();
        let _ = std::process::Command::new("/usr/bin/codesign")
            .args(["--remove-signature"])
            .arg(unsigned_contents.join("MacOS/Dure"))
            .status();
        assert!(sealed_code_hash_without_entitlements(&unsigned, &ours).is_none());

        let release_app = make("App.app", "dure", "0.3.99", "399", false, false);
        assert!(sealed_code_hash_without_entitlements(&release_app, &ours).is_none());

        let wrong_version = make("WrongVer.app", "Dure", "0.1.0", "0", true, false);
        assert!(sealed_code_hash_without_entitlements(&wrong_version, &ours).is_none());

        let wrong_build = make("WrongBuild.app", "Dure", "0.0.1", "1", true, false);
        assert!(sealed_code_hash_without_entitlements(&wrong_build, &ours).is_none());

        let no_ui_element = make("Visible.app", "Dure", "0.0.1", "0", false, false);
        assert!(sealed_code_hash_without_entitlements(&no_ui_element, &ours).is_none());

        assert!(!meets_hardened_without_entitlements(
            &[0; 8],
            &ours,
            &"0".repeat(40),
        ));
        assert!(!self_meets_hardened_without_entitlements(
            &released_starter!().parse().unwrap(),
        ));
    }
}
