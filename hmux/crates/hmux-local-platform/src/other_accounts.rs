//! Whether somebody else can sign in to this Windows computer.
//!
//! A folder outside the person's profile, as on a second drive, usually lets
//! every account of the computer write. That matters only where there is
//! another account that somebody can use.

use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::NO_ERROR;
use windows_sys::Win32::NetworkManagement::NetManagement::{
    DSREG_DEVICE_JOIN, DSREG_JOIN_INFO, FILTER_NORMAL_ACCOUNT, MAX_PREFERRED_LENGTH,
    NetApiBufferFree, NetFreeAadJoinInformation, NetGetAadJoinInformation, NetGetJoinInformation,
    NetSetupDomainName, NetSetupUnknownStatus, NetUserEnum, UF_ACCOUNTDISABLE, USER_INFO_20,
};

use crate::windows_security::{WindowsSecurityError, current_process_sid};

/// Whether an account other than this process's can sign in: another local one
/// that is not disabled, or any of the domain or organisation that the computer
/// belongs to. An error says that Windows did not tell; who asks then has to
/// count on another one.
pub fn another_account_can_sign_in() -> io::Result<bool> {
    Ok(belongs_to_a_domain()? || belongs_to_an_organisation()? || another_local_account()?)
}

fn belongs_to_a_domain() -> io::Result<bool> {
    let mut name = null_mut();
    let mut status = NetSetupUnknownStatus;
    // SAFETY: both outputs are writable, and a null server is this computer.
    let code = unsafe { NetGetJoinInformation(null(), &raw mut name, &raw mut status) };
    let _name = NetBuffer(name.cast());
    answered(code)?;
    if status == NetSetupUnknownStatus {
        return Err(io::Error::other("Windows doesn't know its domain"));
    }
    Ok(status == NetSetupDomainName)
}

/// An organisation's (Entra) computer lets its other people sign in. One that a
/// person only registered with their work account doesn't.
fn belongs_to_an_organisation() -> io::Result<bool> {
    let mut join: *mut DSREG_JOIN_INFO = null_mut();
    // SAFETY: the output is writable, and a null tenant asks for any.
    let code = unsafe { NetGetAadJoinInformation(null(), &raw mut join) };
    if code < 0 {
        return Err(io::Error::from_raw_os_error(code));
    }
    if join.is_null() {
        return Ok(false);
    }
    // SAFETY: the call succeeded and returned one record, freed after this.
    let joined = unsafe { (*join).joinType == DSREG_DEVICE_JOIN };
    // SAFETY: the record is the one this function got, and is not used again.
    unsafe { NetFreeAadJoinInformation(join) };
    Ok(joined)
}

fn another_local_account() -> io::Result<bool> {
    let own = current_process_sid()
        .and_then(|sid| sid.to_string())
        .map_err(WindowsSecurityError::into_io)?;
    let own = own.rsplit('-').next().and_then(|id| id.parse().ok());
    Ok(local_accounts()?
        .iter()
        .any(|account| account.enabled && Some(account.id) != own))
}

struct LocalAccount {
    /// The last part of the account's SID.
    id: u32,
    enabled: bool,
}

fn local_accounts() -> io::Result<Vec<LocalAccount>> {
    let mut records = null_mut();
    let (mut read, mut total) = (0, 0);
    // SAFETY: all outputs are writable, a null server is this computer, and
    // without a resume handle the call returns every account at once.
    let code = unsafe {
        NetUserEnum(
            null(),
            20,
            FILTER_NORMAL_ACCOUNT,
            &raw mut records,
            MAX_PREFERRED_LENGTH,
            &raw mut read,
            &raw mut total,
            null_mut(),
        )
    };
    let records = NetBuffer(records.cast());
    answered(code)?;
    if records.0.is_null() {
        return Err(io::Error::other("Windows named no account"));
    }
    // SAFETY: the call succeeded, so the buffer holds `read` records of level 20
    // and outlives the slice.
    let accounts =
        unsafe { std::slice::from_raw_parts(records.0.cast::<USER_INFO_20>(), read as usize) };
    Ok(accounts
        .iter()
        .map(|account| LocalAccount {
            id: account.usri20_user_id,
            enabled: account.usri20_flags & UF_ACCOUNTDISABLE == 0,
        })
        .collect())
}

fn answered(code: u32) -> io::Result<()> {
    if code == NO_ERROR {
        return Ok(());
    }
    Err(io::Error::from_raw_os_error(
        i32::try_from(code).unwrap_or(i32::MAX),
    ))
}

struct NetBuffer(*mut core::ffi::c_void);

impl Drop for NetBuffer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: a Net* call allocated this buffer, which nobody else frees.
            unsafe { NetApiBufferFree(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_account_is_among_the_local_ones_or_the_computer_is_joined() {
        let own = current_process_sid().unwrap().to_string().unwrap();
        let own: u32 = own.rsplit('-').next().unwrap().parse().unwrap();
        let known = local_accounts().unwrap().iter().any(|one| one.id == own);
        assert!(known || belongs_to_a_domain().unwrap() || belongs_to_an_organisation().unwrap());
    }

    /// Makes a local account and removes it, so it needs an administrator.
    #[test]
    #[ignore = "makes a local account on this computer"]
    fn a_new_account_counts_until_it_is_disabled() {
        let net = |arguments: &[&str]| {
            let net = std::path::Path::new(&std::env::var_os("SystemRoot").unwrap())
                .join(r"System32\net.exe");
            let done = std::process::Command::new(net)
                .arg("user")
                .args(arguments)
                .output()
                .unwrap();
            assert!(done.status.success(), "{done:?}");
        };
        // The ids of the enabled accounts. The test follows its own account by
        // id, not a count of all of them: a shared machine, such as CI's,
        // adds accounts of its own meanwhile (two did on 12-28).
        let enabled = || {
            let accounts = local_accounts().unwrap();
            accounts
                .iter()
                .filter(|account| account.enabled)
                .map(|account| account.id)
                .collect::<std::collections::BTreeSet<_>>()
        };
        let before = enabled();
        net(&["dureother", "Aa1!dure-test", "/add"]);
        let made = (enabled(), another_account_can_sign_in());
        net(&["dureother", "/active:no"]);
        let disabled = enabled();
        net(&["dureother", "/delete"]);
        let gone: Vec<_> = made.0.difference(&disabled).collect();
        assert_eq!(gone.len(), 1, "one account was disabled: {gone:?}");
        assert!(!before.contains(gone[0]), "the new account counted");
        assert!(made.1.unwrap());
    }
}
