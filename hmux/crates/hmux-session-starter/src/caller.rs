//! Who may have a starter start something: a program of Dure's that runs with
//! Dure's permissions already. Being signed by Dure's team is not enough:
//! anybody can start those programs. So the program that macOS holds
//! responsible for the one that asks must be the released app or a starter,
//! which has the app's identifier.

use std::ffi::c_void;

use dure_code_signature::{AuditToken, hardened, meets, released};
use mach2::kern_return::KERN_SUCCESS;
use mach2::task::task_info;
use mach2::task_info::{TASK_AUDIT_TOKEN, TASK_AUDIT_TOKEN_COUNT};
use mach2::traps::mach_task_self;

const DURE: &str = released!("io.hebbian.ade");
const DURES_TEAM: &str = released!();

pub fn may_ask(asker: &AuditToken) -> bool {
    is(asker, DURES_TEAM) && responsible_for(asker).is_some_and(|program| is(&program, DURE))
}

/// Whether macOS counts no other process to this one. launchd makes a session's
/// starter responsible for itself; a starter that another process started, or
/// one macOS cannot judge, has another process counted to it and starts nothing.
pub fn no_other_process_counted() -> bool {
    own_token().is_some_and(|own| responsible_for(&own) == Some(own))
}

/// This process's audit token.
fn own_token() -> Option<AuditToken> {
    let mut token = AuditToken::default();
    let mut count = TASK_AUDIT_TOKEN_COUNT;
    // SAFETY: the buffer holds the eight words the flavor writes, as count says.
    let code = unsafe {
        task_info(
            mach_task_self(),
            TASK_AUDIT_TOKEN,
            token.as_mut_ptr().cast(),
            &mut count,
        )
    };
    (code == KERN_SUCCESS).then_some(token)
}

fn is(program: &AuditToken, requirement: &str) -> bool {
    requirement
        .parse()
        .is_ok_and(|requirement| meets(program, &requirement))
        && hardened(program)
}

/// The process that macOS holds responsible for the one `token` names. macOS
/// has this function from before 15 on, but documents it nowhere, so it is
/// looked up while running. `None` without it or without an answer.
pub fn responsible_for(token: &AuditToken) -> Option<AuditToken> {
    // The token by value, which arm64 passes as a pointer to a copy; where the
    // answer goes; and two more answers that nobody needs here.
    type Lookup =
        unsafe extern "C" fn(*const AuditToken, *mut AuditToken, *mut c_void, *mut c_void) -> i32;
    if !cfg!(target_arch = "aarch64") {
        return None;
    }
    // SAFETY: the name is a C string.
    let found = unsafe {
        libc::dlsym(
            libc::RTLD_DEFAULT,
            c"responsibility_get_responsible_audit_token_for_audit_token".as_ptr(),
        )
    };
    if found.is_null() {
        return None;
    }
    // SAFETY: the function has this shape on arm64.
    let lookup: Lookup = unsafe { std::mem::transmute::<*mut c_void, Lookup>(found) };
    let copy = *token;
    let mut responsible = AuditToken::default();
    // SAFETY: both tokens are eight words that outlive the call.
    let code = unsafe {
        lookup(
            &copy,
            &mut responsible,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (code == 0 && responsible != AuditToken::default()).then_some(responsible)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::tests::token_of_this_process;

    #[test]
    fn a_program_that_is_not_dures_may_not_ask() {
        let token = token_of_this_process();
        // A rule that did not parse would refuse Dure as well.
        for rule in [DURE, DURES_TEAM] {
            assert!(!meets(&token, &rule.parse().expect("a code requirement")));
        }
        assert!(!may_ask(&token));
    }

    #[test]
    fn macos_names_the_responsible_process() {
        unsafe extern "C" {
            fn responsibility_get_pid_responsible_for_pid(pid: i32) -> i32;
        }
        let token = token_of_this_process();
        // SAFETY: the function takes and returns a plain number.
        let expected =
            unsafe { responsibility_get_pid_responsible_for_pid(std::process::id() as i32) };
        // The pid is the sixth word of an audit token.
        assert_eq!(
            responsible_for(&token).map(|found| found[5] as i32),
            Some(expected)
        );
    }

    #[test]
    fn this_starter_has_no_other_process_counted_to_it_only_when_it_is_its_own() {
        // A cargo test process is a child of the test runner, which macOS counts
        // to it, so the real answer here is false. The hosted-Mac run checks a
        // process that launchd started, which is its own.
        let own = own_token().unwrap();
        assert_eq!(
            no_other_process_counted(),
            responsible_for(&own) == Some(own)
        );
    }

    #[test]
    fn a_process_that_is_gone_has_none() {
        let mut token = token_of_this_process();
        // Another use of the same pid.
        token[7] = token[7].wrapping_add(1);
        assert_eq!(responsible_for(&token), None);
    }
}
