//! Who may have a starter start something: a program of Dure's that runs with
//! Dure's permissions already. Being signed by Dure's team is not enough:
//! anybody can start those programs. So the program that macOS holds
//! responsible for the one that asks must be the released app or a starter,
//! which has the app's identifier.

use std::ffi::c_void;

use dure_code_signature::{AuditToken, hardened, meets, released};

const DURE: &str = released!("io.hebbian.ade");
const DURES_TEAM: &str = released!();

pub fn may_ask(asker: &AuditToken) -> bool {
    is(asker, DURES_TEAM) && responsible_for(asker).is_some_and(|program| is(&program, DURE))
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
    fn a_process_that_is_gone_has_none() {
        let mut token = token_of_this_process();
        // Another use of the same pid.
        token[7] = token[7].wrapping_add(1);
        assert_eq!(responsible_for(&token), None);
    }
}
