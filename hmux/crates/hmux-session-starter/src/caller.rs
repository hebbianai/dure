//! Who may have a starter start something: a program of Dure's that runs with
//! Dure's permissions already. Being signed by Dure's team is not enough:
//! anybody can start those programs. So the program that macOS holds
//! responsible for the one that asks must be the released app or a starter,
//! which has the app's identifier.

use std::ffi::c_void;

use dure_code_signature::{
    AuditToken, hardened, meets, released, released_starter,
    self_meets_hardened_without_entitlements,
};
use mach2::kern_return::KERN_SUCCESS;
use mach2::task::task_info;
use mach2::task_info::{TASK_AUDIT_TOKEN, TASK_AUDIT_TOKEN_COUNT};
use mach2::traps::mach_task_self;

const DURE: &str = released!("io.hebbian.ade");
const DURES_TEAM: &str = released!();
const RELEASED_STARTER: &str = released_starter!();
/// `PROC_UID_ONLY` from `<sys/proc_info.h>`.
const PROC_UID_ONLY: u32 = 4;
const PROCESS_CENSUS_SLACK: usize = 64;
const PROCESS_CENSUS_ATTEMPTS: usize = 4;

pub fn may_ask(asker: &AuditToken) -> bool {
    is(asker, DURES_TEAM) && responsible_for(asker).is_some_and(|program| is(&program, DURE))
}

/// Whether this running process itself is the released, hardened,
/// entitlement-free session starter.
pub fn is_released_starter_self() -> bool {
    RELEASED_STARTER
        .parse()
        .is_ok_and(|requirement| self_meets_hardened_without_entitlements(&requirement))
}

/// Whether this starter is responsible for itself and macOS counts no other
/// process to it, or `false` when macOS cannot tell.
pub fn no_other_process_counted() -> bool {
    let Some(own) = own_token() else {
        return false;
    };
    if responsible_for(&own) != Some(own) {
        return false;
    }
    let Ok(me) = libc::pid_t::try_from(own[5]) else {
        return false;
    };
    if me <= 0 || !has_no_children(me) {
        return false;
    }
    let Some(lookup) = responsible_pid_lookup() else {
        return false;
    };
    let Some(pids) = own_uid_pids() else {
        return false;
    };
    let mut saw_self = false;
    for pid in pids {
        if pid <= 0 {
            continue;
        }
        // SAFETY: `lookup` is `responsibility_get_pid_responsible_for_pid`;
        // clear errno first so an error is never read from an earlier call.
        let (responsible, error) = unsafe {
            *libc::__error() = 0;
            let responsible = lookup(pid);
            (responsible, *libc::__error())
        };
        if pid == me {
            if responsible != me {
                return false;
            }
            saw_self = true;
            continue;
        }
        if responsible == me {
            return false;
        }
        if responsible < 0 && error != libc::ESRCH {
            return false;
        }
    }
    saw_self
}

fn has_no_children(me: libc::pid_t) -> bool {
    let mut child: libc::pid_t = 0;
    // SAFETY: `child` holds one `pid_t`; `proc_listchildpids` returns the count
    // of matching pids written, or -1 on error.
    let count = unsafe {
        libc::proc_listchildpids(
            me,
            std::ptr::from_mut(&mut child).cast(),
            std::mem::size_of::<libc::pid_t>() as libc::c_int,
        )
    };
    count == 0
}

fn responsible_pid_lookup() -> Option<unsafe extern "C" fn(libc::pid_t) -> libc::pid_t> {
    type Lookup = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;
    // SAFETY: the name is a C string.
    let found = unsafe {
        libc::dlsym(
            libc::RTLD_DEFAULT,
            c"responsibility_get_pid_responsible_for_pid".as_ptr(),
        )
    };
    (!found.is_null()).then(|| {
        // SAFETY: the function takes and returns a `pid_t`.
        unsafe { std::mem::transmute::<*mut c_void, Lookup>(found) }
    })
}

fn own_uid_pids() -> Option<Vec<libc::pid_t>> {
    // SAFETY: `geteuid` has no arguments and cannot fail.
    let uid = unsafe { libc::geteuid() };
    // SAFETY: a null buffer asks libproc for the current buffer size in bytes.
    let estimate = unsafe { libc::proc_listpids(PROC_UID_ONLY, uid, std::ptr::null_mut(), 0) };
    let estimate = usize::try_from(estimate).ok().filter(|bytes| *bytes > 0)?;
    let mut capacity =
        (estimate / std::mem::size_of::<libc::pid_t>()).saturating_add(PROCESS_CENSUS_SLACK);
    for _ in 0..PROCESS_CENSUS_ATTEMPTS {
        let mut pids = vec![0 as libc::pid_t; capacity];
        let byte_len = pids
            .len()
            .checked_mul(std::mem::size_of::<libc::pid_t>())
            .and_then(|bytes| libc::c_int::try_from(bytes).ok())?;
        // SAFETY: `pids` is writable for `byte_len` bytes.
        let bytes =
            unsafe { libc::proc_listpids(PROC_UID_ONLY, uid, pids.as_mut_ptr().cast(), byte_len) };
        let written = usize::try_from(bytes).ok().filter(|bytes| *bytes > 0)?;
        if written < byte_len as usize {
            pids.truncate(written / std::mem::size_of::<libc::pid_t>());
            return Some(pids);
        }
        capacity = capacity.saturating_mul(2);
    }
    None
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
    (code == KERN_SUCCESS && count == TASK_AUDIT_TOKEN_COUNT).then_some(token)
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
        let own = own_token().unwrap();
        assert_eq!(own[5], std::process::id());
        if responsible_for(&own) != Some(own) {
            assert!(!no_other_process_counted());
        }
    }

    #[test]
    fn a_process_that_is_gone_has_none() {
        let mut token = token_of_this_process();
        // Another use of the same pid.
        token[7] = token[7].wrapping_add(1);
        assert_eq!(responsible_for(&token), None);
    }
}
