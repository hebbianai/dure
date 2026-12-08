//! The system's own question on macOS: Touch ID or the account password.
//!
//! The system draws this prompt and checks the answer, outside the app. Typed
//! input does reach its password field, so what keeps an agent out is that it
//! has no finger and does not know the account password.

use std::sync::mpsc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_foundation::{ns_string, NSArray, NSError, NSGlobalDomain, NSString, NSUserDefaults};
use objc2_local_authentication::{LAContext, LAError, LAPolicy};

use super::PresenceError;

/// The language the system's own sentence is in: the first one the account
/// prefers. The app's preferences can name another one, and any program can
/// write those, so they are not asked.
pub(super) fn language() -> Option<String> {
    let defaults = NSUserDefaults::standardUserDefaults();
    // SAFETY: a constant of the framework.
    let account = defaults.persistentDomainForName(unsafe { NSGlobalDomain })?;
    let preferred = account.objectForKey(ns_string!("AppleLanguages"))?;
    let first = preferred.downcast::<NSArray>().ok()?.firstObject()?;
    Some(first.downcast::<NSString>().ok()?.to_string())
}

/// Shows `reason` after the app's name, and returns once the person passed.
/// Blocks until the prompt is answered.
pub(super) fn ask(reason: &str) -> Result<(), PresenceError> {
    // A context that has been answered can answer again by itself, so each
    // question gets a new one.
    // SAFETY: a plain initializer, which any thread may call.
    ask_in(&unsafe { LAContext::new() }, reason)
}

fn ask_in(context: &Retained<LAContext>, reason: &str) -> Result<(), PresenceError> {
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
    answered.recv().unwrap_or(Err(PresenceError::Unavailable))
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

    /// The real framework, with its prompt turned off: no person, no pass.
    #[test]
    fn the_system_does_not_pass_without_a_person() {
        let context = unsafe { LAContext::new() };
        unsafe { context.setInteractionNotAllowed(true) };
        let answer = ask_in(&context, "run a test");
        assert_eq!(answer.unwrap_err(), PresenceError::Unavailable);
    }
}
