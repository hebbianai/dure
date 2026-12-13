//! The system's own question on macOS, through LocalAuthentication.

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSGlobalDomain, NSString, NSURL, NSUserDefaults, ns_string,
};
use objc2_local_authentication::{LAContext, LAError, LAPolicy};

use super::{Languages, PresenceError};

/// The settings of the whole computer, which only an administrator can write.
const COMPUTER: &str = "/Library/Preferences/.GlobalPreferences.plist";

/// The first language each of them prefers.
pub(super) fn languages() -> Languages {
    let computer = NSURL::fileURLWithPath(&NSString::from_str(COMPUTER));
    let defaults = NSUserDefaults::standardUserDefaults();
    // SAFETY: a constant of the framework.
    let account = defaults.persistentDomainForName(unsafe { NSGlobalDomain });
    Languages {
        // Read from the file itself. Asked through the app's preferences, an
        // account's own setting would answer in its place.
        // SAFETY: a property list's keys are strings, and its values are
        // checked before they are used.
        computer: unsafe { NSDictionary::dictionaryWithContentsOfURL_error(&computer) }
            .ok()
            .and_then(|settings| preferred(&settings)),
        account: account.and_then(|settings| preferred(&settings)),
    }
}

fn preferred(settings: &NSDictionary<NSString, AnyObject>) -> Option<String> {
    let languages = settings.objectForKey(ns_string!("AppleLanguages"))?;
    let first = languages.downcast::<NSArray>().ok()?.firstObject()?;
    Some(first.downcast::<NSString>().ok()?.to_string())
}

/// Shows `reason` after the program's name, and returns once the person
/// passed, or `limit` has gone by. Blocks until then.
pub(super) fn ask(reason: &str, limit: Option<Duration>) -> Result<(), PresenceError> {
    // A context that has been answered can answer again by itself, so each
    // question gets a new one.
    // SAFETY: a plain initializer, which any thread may call.
    ask_in(&unsafe { LAContext::new() }, reason, limit)
}

fn ask_in(
    context: &Retained<LAContext>,
    reason: &str,
    limit: Option<Duration>,
) -> Result<(), PresenceError> {
    let (answer, answered) = mpsc::sync_channel(1);
    let reply = RcBlock::new(move |passed: Bool, error: *mut NSError| {
        // SAFETY: the system passes null or an error that lives for this call.
        let code = unsafe { error.as_ref() }.map(|error| error.code());
        let _ = answer.try_send(outcome(passed.as_bool(), code));
    });
    // SAFETY: the block owns only a channel sender, which may be used from the
    // private queue the system answers on.
    unsafe {
        context.evaluatePolicy_localizedReason_reply(
            LAPolicy::DeviceOwnerAuthentication,
            &NSString::from_str(reason),
            &reply,
        );
    }
    drop(reply);
    let answer = match limit {
        None => answered.recv(),
        Some(limit) => answered.recv_timeout(limit).or_else(|_| {
            // Nobody answered in time: close the prompt, which answers as
            // cancelled.
            // SAFETY: invalidating a context any thread holds is allowed.
            unsafe { context.invalidate() };
            answered.recv()
        }),
    };
    answer.unwrap_or(Err(PresenceError::Unavailable))
}

/// `<bsm/audit.h>`'s `auditinfo_addr`: who a process is to the audit system,
/// with its session's flags.
#[repr(C)]
struct AuditInfo {
    auid: u32,
    mask: [u32; 2],
    port: i32,
    address_type: u32,
    address: [u32; 4],
    asid: i32,
    flags: u64,
}

unsafe extern "C" {
    fn getaudit_addr(info: *mut AuditInfo, length: libc::c_int) -> libc::c_int;
}

/// `<bsm/audit_session.h>`: the session can reach the window server.
const AU_SESSION_FLAG_HAS_GRAPHIC_ACCESS: u64 = 0x0010;

pub(super) fn graphical_session() -> bool {
    let mut info = std::mem::MaybeUninit::<AuditInfo>::zeroed();
    // SAFETY: `info` is a writable buffer of the length passed, which the
    // kernel fills.
    let status = unsafe {
        getaudit_addr(
            info.as_mut_ptr(),
            std::mem::size_of::<AuditInfo>() as libc::c_int,
        )
    };
    // SAFETY: zeroed, then filled by the kernel when it succeeded.
    status == 0 && unsafe { info.assume_init() }.flags & AU_SESSION_FLAG_HAS_GRAPHIC_ACCESS != 0
}

/// Only a pass without an error is a person.
fn outcome(passed: bool, code: Option<isize>) -> Result<(), PresenceError> {
    match code.map(LAError) {
        None if passed => Ok(()),
        Some(LAError::UserCancel | LAError::SystemCancel | LAError::AppCancel) => {
            Err(PresenceError::Cancelled)
        }
        Some(LAError::AuthenticationFailed) => Err(PresenceError::Failed),
        _ => Err(PresenceError::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_pass_without_an_error_is_a_person() {
        assert!(outcome(true, None).is_ok());
        for (passed, code, expected) in [
            (false, None, PresenceError::Unavailable),
            (
                true,
                Some(LAError::AuthenticationFailed),
                PresenceError::Failed,
            ),
            (
                false,
                Some(LAError::AuthenticationFailed),
                PresenceError::Failed,
            ),
            (false, Some(LAError::UserCancel), PresenceError::Cancelled),
            (false, Some(LAError::SystemCancel), PresenceError::Cancelled),
            (false, Some(LAError::AppCancel), PresenceError::Cancelled),
            (
                false,
                Some(LAError::PasscodeNotSet),
                PresenceError::Unavailable,
            ),
            (
                false,
                Some(LAError::NotInteractive),
                PresenceError::Unavailable,
            ),
            (false, Some(LAError(-9999)), PresenceError::Unavailable),
        ] {
            let answer = outcome(passed, code.map(|code| code.0));
            assert_eq!(answer.unwrap_err(), expected, "{passed} {code:?}");
        }
    }

    /// No program of an account can put another language in the computer's
    /// place. Where the setting is missing, the words are in English first.
    #[test]
    fn the_computers_language_is_an_administrators() {
        use std::os::unix::fs::MetadataExt;
        let folder = std::path::Path::new(COMPUTER).parent().unwrap();
        for path in [folder, std::path::Path::new(COMPUTER)] {
            if let Ok(found) = std::fs::metadata(path) {
                assert_eq!((found.uid(), found.mode() & 0o002), (0, 0), "{path:?}");
            }
        }
    }

    /// The real framework, with its prompt turned off: no person, no pass.
    #[test]
    fn the_system_does_not_pass_without_a_person() {
        let context = unsafe { LAContext::new() };
        unsafe { context.setInteractionNotAllowed(true) };
        let answer = ask_in(&context, "run a test", Some(Duration::from_secs(5)));
        assert_eq!(answer.unwrap_err(), PresenceError::Unavailable);
    }

    /// The kernel's answer for this test's own session, which is whatever
    /// started it; what is checked here is that the call itself succeeds.
    #[test]
    fn the_audit_session_can_be_read() {
        let mut info = std::mem::MaybeUninit::<AuditInfo>::zeroed();
        let status = unsafe {
            getaudit_addr(
                info.as_mut_ptr(),
                std::mem::size_of::<AuditInfo>() as libc::c_int,
            )
        };
        assert_eq!(status, 0);
        assert_eq!(std::mem::size_of::<AuditInfo>(), 48);
        let _ = graphical_session();
    }
}
