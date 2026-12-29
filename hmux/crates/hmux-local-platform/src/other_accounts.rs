//! Whether somebody else can sign in to this Windows computer.
//!
//! A folder outside the person's profile, as on a second drive, usually lets
//! every account of the computer write. That matters only where there is
//! another account that somebody can use.

use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::NO_ERROR;
use windows_sys::Win32::NetworkManagement::NetManagement::{
    DSREG_DEVICE_JOIN, DSREG_JOIN_INFO, FILTER_NORMAL_ACCOUNT, LOCALGROUP_MEMBERS_INFO_0,
    MAX_PREFERRED_LENGTH, NERR_UserNotFound, NetApiBufferFree, NetFreeAadJoinInformation,
    NetGetAadJoinInformation, NetGetJoinInformation, NetLocalGroupGetMembers, NetSetupDomainName,
    NetSetupUnknownStatus, NetUserEnum, NetUserGetInfo, UF_ACCOUNTDISABLE, USER_INFO_0,
    USER_INFO_23,
};
use windows_sys::Win32::Security::PSID;

use crate::windows_security::{WindowsSecurityError, copy_sid, current_process_sid};

/// The accounts Codex's sandbox runs commands with, for whoever uses Codex on
/// this computer, and the group they are in. Only an administrator can make
/// such an account or put one in the group.
const SANDBOX_GROUP: &str = "CodexSandboxUsers";
const SANDBOX_ACCOUNTS: [&str; 2] = ["CodexSandboxOffline", "CodexSandboxOnline"];

/// Whether an account other than this process's can sign in: another local one
/// that is not disabled and not a sandbox's, or any of the domain or
/// organisation that the computer belongs to. An error says that Windows did
/// not tell; who asks then has to count on another one.
pub fn another_account_can_sign_in() -> io::Result<bool> {
    Ok(belongs_to_a_domain()?
        || belongs_to_an_organisation()?
        || another_accounts_name()?.is_some())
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

/// The name of a local account that [`another_account_can_sign_in`] counts.
/// `None` where only a domain or an organisation does: this computer doesn't
/// list their accounts.
pub fn another_accounts_name() -> io::Result<Option<String>> {
    let own = current_process_sid()
        .and_then(|sid| sid.to_string())
        .map_err(WindowsSecurityError::into_io)?;
    // Where Windows doesn't tell who is in the group, each account is a person.
    let sandbox = local_group(SANDBOX_GROUP).unwrap_or_default();
    Ok(a_person_besides(&own, &local_accounts()?, &sandbox).map(|account| account.name.clone()))
}

/// The first of `accounts` that can sign in and is neither `own` nor a
/// sandbox's: one by name that is also in the sandbox's group.
fn a_person_besides<'a>(
    own: &str,
    accounts: &'a [LocalAccount],
    sandbox: &[String],
) -> Option<&'a LocalAccount> {
    accounts.iter().find(|account| {
        let sandboxed = sandbox.contains(&account.sid)
            && SANDBOX_ACCOUNTS
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&account.name));
        account.enabled && account.sid != own && !sandboxed
    })
}

struct LocalAccount {
    name: String,
    sid: String,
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
            0,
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
    // SAFETY: the call succeeded, so the buffer holds `read` records of level 0
    // and outlives the slice.
    let names =
        unsafe { std::slice::from_raw_parts(records.0.cast::<USER_INFO_0>(), read as usize) };
    names
        .iter()
        // SAFETY: the names lie in the buffer, which is still alive.
        .filter_map(|one| unsafe { local_account(one.usri0_name) }.transpose())
        .collect()
}

/// The account of this name, or `None` where it was removed meanwhile. The list
/// of accounts doesn't tell a SID, so Windows is asked for each.
///
/// # Safety
/// `name` is a NUL-terminated string that lives during the call.
unsafe fn local_account(name: *const u16) -> io::Result<Option<LocalAccount>> {
    let mut record = null_mut();
    // SAFETY: the caller vouches for the name, the output is writable, and a
    // null server is this computer.
    let code = unsafe { NetUserGetInfo(null(), name, 23, &raw mut record) };
    let record = NetBuffer(record.cast());
    if code == NERR_UserNotFound {
        return Ok(None);
    }
    answered(code)?;
    if record.0.is_null() {
        return Err(io::Error::other("Windows told nothing of an account"));
    }
    // SAFETY: the call succeeded, so the buffer holds one record of level 23
    // and outlives the reference.
    let account = unsafe { &*record.0.cast::<USER_INFO_23>() };
    Ok(Some(LocalAccount {
        // SAFETY: the name lies in the buffer, which is still alive.
        name: unsafe { text(account.usri23_name) }?,
        // SAFETY: and so does the SID.
        sid: unsafe { sid_text(account.usri23_user_sid) }?,
        enabled: account.usri23_flags & UF_ACCOUNTDISABLE == 0,
    }))
}

/// The SIDs of the members of a group of this computer. An error also where
/// there is no such group.
fn local_group(name: &str) -> io::Result<Vec<String>> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut records = null_mut();
    let (mut read, mut total) = (0, 0);
    // SAFETY: the name is NUL-terminated, all outputs are writable, a null
    // server is this computer, and without a resume handle the call returns
    // every member at once.
    let code = unsafe {
        NetLocalGroupGetMembers(
            null(),
            name.as_ptr(),
            0,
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
        return Ok(Vec::new());
    }
    // SAFETY: the call succeeded, so the buffer holds `read` records of level 0
    // and outlives the slice.
    let members = unsafe {
        std::slice::from_raw_parts(records.0.cast::<LOCALGROUP_MEMBERS_INFO_0>(), read as usize)
    };
    members
        .iter()
        // SAFETY: the SIDs lie in the buffer, which is still alive.
        .map(|member| unsafe { sid_text(member.lgrmi0_sid) })
        .collect()
}

/// `sid` as in `S-1-5-18`.
///
/// # Safety
/// `sid` lies in a buffer that lives during the call.
unsafe fn sid_text(sid: PSID) -> io::Result<String> {
    copy_sid(sid, "NetApi")
        .and_then(|sid| sid.to_string())
        .map_err(WindowsSecurityError::into_io)
}

/// # Safety
/// `text` is null or a NUL-terminated string that lives during the call.
unsafe fn text(text: *const u16) -> io::Result<String> {
    if text.is_null() {
        return Err(io::Error::other("Windows gave an account no name"));
    }
    let mut length = 0;
    // SAFETY: the caller vouches for the NUL that ends the string.
    while unsafe { *text.add(length) } != 0 {
        length += 1;
    }
    // SAFETY: the units before the NUL were just read.
    let units = unsafe { std::slice::from_raw_parts(text, length) };
    Ok(String::from_utf16_lossy(units))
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
    use std::sync::{Mutex, PoisonError};

    /// The computer's accounts, which one test at a time changes.
    static ACCOUNTS: Mutex<()> = Mutex::new(());

    #[test]
    fn this_account_is_among_the_local_ones_or_the_computer_is_joined() {
        let own = current_process_sid().unwrap().to_string().unwrap();
        let known = local_accounts().unwrap().iter().any(|one| one.sid == own);
        assert!(known || belongs_to_a_domain().unwrap() || belongs_to_an_organisation().unwrap());
    }

    #[test]
    fn a_sandboxs_account_is_nobody_and_a_persons_is_somebody() {
        let account = |name: &str, id: u32, enabled| LocalAccount {
            name: name.into(),
            sid: format!("S-1-5-21-1-2-3-{id}"),
            enabled,
        };
        let sid = |id: u32| format!("S-1-5-21-1-2-3-{id}");
        let mut accounts = vec![
            account("person", 1001, true),
            account("Guest", 501, false),
            account("CodexSandboxOffline", 1004, true),
            account("CodexSandboxOnline", 1005, true),
        ];
        let group = [sid(1004), sid(1005)];
        let somebody = |own, accounts: &[LocalAccount], group: &[String]| {
            a_person_besides(&sid(own), accounts, group).map(|account| account.name.clone())
        };
        assert_eq!(somebody(1001, &accounts, &group), None);
        // Windows doesn't tell who is in the group, or the account isn't.
        let offline = somebody(1001, &accounts, &[]);
        assert_eq!(offline.as_deref(), Some("CodexSandboxOffline"));
        let online = somebody(1001, &accounts, &group[..1]);
        assert_eq!(online.as_deref(), Some("CodexSandboxOnline"));
        // Seen from the sandbox, the person is somebody else.
        assert_eq!(somebody(1004, &accounts, &group).as_deref(), Some("person"));
        // A person's account in that group stays a person's.
        accounts.push(account("second", 1006, true));
        let group = [sid(1004), sid(1005), sid(1006)];
        assert_eq!(somebody(1001, &accounts, &group).as_deref(), Some("second"));
    }

    /// Makes a local account and removes it, so it needs an administrator.
    #[test]
    #[ignore = "makes a local account on this computer"]
    fn a_new_account_counts_until_it_is_disabled() {
        let _alone = ACCOUNTS.lock().unwrap_or_else(PoisonError::into_inner);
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
                .map(|account| account.sid.clone())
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

    /// Makes the sandbox's accounts and group and removes them, so it needs an
    /// administrator and a computer without Codex's own.
    #[test]
    #[ignore = "makes local accounts and a group on this computer"]
    fn a_sandboxs_accounts_count_only_outside_their_group() {
        let _alone = ACCOUNTS.lock().unwrap_or_else(PoisonError::into_inner);
        let net = |arguments: &[&str]| {
            let net = std::path::Path::new(&std::env::var_os("SystemRoot").unwrap())
                .join(r"System32\net.exe");
            let done = std::process::Command::new(net)
                .args(arguments)
                .output()
                .unwrap();
            assert!(done.status.success(), "{done:?}");
        };
        const PERSON: &str = "dureperson";
        // The accounts this test doesn't own don't matter to it.
        let made_here = |accounts: Vec<LocalAccount>| {
            let made = |one: &LocalAccount| {
                one.name == PERSON || SANDBOX_ACCOUNTS.contains(&one.name.as_str())
            };
            accounts.into_iter().filter(made).collect::<Vec<_>>()
        };
        let own = current_process_sid().unwrap().to_string().unwrap();
        for name in SANDBOX_ACCOUNTS {
            net(&["user", name, "Aa1!dure-test", "/add"]);
        }
        let without = a_person_besides(
            &own,
            &made_here(local_accounts().unwrap()),
            &local_group(SANDBOX_GROUP).unwrap_or_default(),
        )
        .is_some();
        net(&["localgroup", SANDBOX_GROUP, "/add"]);
        for name in SANDBOX_ACCOUNTS {
            net(&["localgroup", SANDBOX_GROUP, name, "/add"]);
        }
        let accounts = made_here(local_accounts().unwrap());
        let group = local_group(SANDBOX_GROUP).unwrap();
        let with = a_person_besides(&own, &accounts, &group).is_some();
        net(&["user", PERSON, "Aa1!dure-test", "/add"]);
        let person = a_person_besides(&own, &made_here(local_accounts().unwrap()), &group)
            .map(|account| account.name.clone());
        net(&["localgroup", SANDBOX_GROUP, PERSON, "/add"]);
        let person_in_the_group = a_person_besides(
            &own,
            &made_here(local_accounts().unwrap()),
            &local_group(SANDBOX_GROUP).unwrap(),
        )
        .is_some();
        net(&["user", PERSON, "/delete"]);
        net(&["localgroup", SANDBOX_GROUP, "/delete"]);
        for name in SANDBOX_ACCOUNTS {
            net(&["user", name, "/delete"]);
        }
        assert_eq!((accounts.len(), group.len()), (2, 2));
        assert!(
            without,
            "without the group they are accounts like any other"
        );
        assert!(!with, "in the group they are a sandbox's");
        assert_eq!(person.as_deref(), Some(PERSON), "beside them");
        assert!(person_in_the_group, "also as a member of their group");
    }
}
