//! Who besides its owner may write a file or folder that Dure trusts as
//! owner-controlled, such as a project root and its Git metadata.
//!
//! Write access for other users is always refused. Group write is accepted
//! only when the group is the owner's private group: the owner's primary
//! group, named after the owner, with no other member, whether listed in the
//! group or holding it as their own primary group. Distributions that give
//! every user such a group run logins with umask 0002, so ordinary folders
//! there are group-writable without being shared with anyone.

#[cfg(unix)]
use std::ffi::{CStr, OsString};
#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
#[cfg(unix)]
use std::sync::{Mutex, PoisonError};

use dure_private_files::Entry;

/// A user account as the account database reports it.
#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Account {
    pub(crate) name: Vec<u8>,
    pub(crate) primary_gid: u32,
}

/// A group and the members it lists. Accounts holding the group as their
/// primary group are not listed; `AccountDirectory::primary_group_holders`
/// reports those.
#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Group {
    pub(crate) name: Vec<u8>,
    pub(crate) members: Vec<Vec<u8>>,
}

/// The account facts the rule reads. A lookup that cannot answer returns
/// `None`, and the rule then refuses group write.
#[cfg(unix)]
pub(crate) trait AccountDirectory {
    fn account(&self, uid: u32) -> Option<Account>;
    fn group(&self, gid: u32) -> Option<Group>;
    /// Every account whose primary group is `gid`, or `None` when the
    /// account database could not be read to its end.
    fn primary_group_holders(&self, gid: u32) -> Option<Vec<u32>>;
}

/// Whether `entry`'s permission bits let nobody but its owner write it.
#[cfg(unix)]
pub(crate) fn writable_only_by_owner(entry: &Entry, accounts: &impl AccountDirectory) -> bool {
    let metadata = entry.metadata();
    let mode = metadata.mode();
    mode & 0o002 == 0
        && (mode & 0o020 == 0 || is_owner_private_group(accounts, metadata.uid(), metadata.gid()))
}

#[cfg(unix)]
fn is_owner_private_group(accounts: &impl AccountDirectory, uid: u32, gid: u32) -> bool {
    let Some(owner) = accounts
        .account(uid)
        .filter(|owner| owner.primary_gid == gid)
    else {
        return false;
    };
    // The matching name is the private-group convention. It also keeps a
    // shared primary group from passing when the account database cannot
    // list accounts that a directory service holds.
    accounts.group(gid).is_some_and(|group| {
        group.name == owner.name && group.members.iter().all(|member| *member == owner.name)
    }) && accounts
        .primary_group_holders(gid)
        .is_some_and(|holders| holders.iter().all(|holder| *holder == uid))
}

/// The process's account database: local files and any configured
/// directory service.
pub(crate) struct SystemAccounts;

/// The home directory the account database records for the user this
/// process runs as, whatever `$HOME` says: a disposable test root sets
/// `HOME` too, so only the record tells the person's own home from it.
#[cfg(unix)]
pub(crate) fn account_home() -> Option<PathBuf> {
    let uid = unsafe { libc::geteuid() };
    with_entry_buffer(|buffer| {
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found = std::ptr::null_mut();
        let status = unsafe {
            libc::getpwuid_r(
                uid,
                &mut entry,
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut found,
            )
        };
        let home = (!found.is_null() && !entry.pw_dir.is_null())
            .then(|| PathBuf::from(OsString::from_vec(c_bytes(entry.pw_dir))));
        (status, home.filter(|home| home.is_absolute()))
    })
}

#[cfg(unix)]
const INITIAL_ENTRY_BUFFER_BYTES: usize = 1024;
#[cfg(unix)]
const MAX_ENTRY_BUFFER_BYTES: usize = 1 << 20;

/// `getpwent` walks one cursor shared by the whole process.
#[cfg(unix)]
static ACCOUNT_WALK: Mutex<()> = Mutex::new(());

#[cfg(unix)]
impl AccountDirectory for SystemAccounts {
    fn account(&self, uid: u32) -> Option<Account> {
        with_entry_buffer(|buffer| {
            let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
            let mut found = std::ptr::null_mut();
            let status = unsafe {
                libc::getpwuid_r(
                    uid,
                    &mut entry,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut found,
                )
            };
            let account = (!found.is_null()).then(|| Account {
                name: c_bytes(entry.pw_name),
                primary_gid: entry.pw_gid,
            });
            (status, account)
        })
    }

    fn group(&self, gid: u32) -> Option<Group> {
        with_entry_buffer(|buffer| {
            let mut entry: libc::group = unsafe { std::mem::zeroed() };
            let mut found = std::ptr::null_mut();
            let status = unsafe {
                libc::getgrgid_r(
                    gid,
                    &mut entry,
                    buffer.as_mut_ptr(),
                    buffer.len(),
                    &mut found,
                )
            };
            let group = (!found.is_null()).then(|| Group {
                name: c_bytes(entry.gr_name),
                members: c_bytes_list(entry.gr_mem),
            });
            (status, group)
        })
    }

    fn primary_group_holders(&self, gid: u32) -> Option<Vec<u32>> {
        let _walk = ACCOUNT_WALK.lock().unwrap_or_else(PoisonError::into_inner);
        let mut holders = Vec::new();
        unsafe { libc::setpwent() };
        let complete = loop {
            if !clear_errno() {
                break false;
            }
            let entry = unsafe { libc::getpwent() };
            if entry.is_null() {
                // The end of the database leaves errno clear or ENOENT;
                // anything else means the walk stopped early.
                let errno = std::io::Error::last_os_error().raw_os_error();
                break matches!(errno, Some(0) | Some(libc::ENOENT));
            }
            let entry = unsafe { &*entry };
            if entry.pw_gid == gid {
                holders.push(entry.pw_uid);
            }
        };
        unsafe { libc::endpwent() };
        complete.then_some(holders)
    }
}

/// Runs a reentrant database lookup, growing its buffer while it reports
/// `ERANGE`.
#[cfg(unix)]
fn with_entry_buffer<T>(
    mut lookup: impl FnMut(&mut [libc::c_char]) -> (libc::c_int, Option<T>),
) -> Option<T> {
    let mut buffer = vec![0; INITIAL_ENTRY_BUFFER_BYTES];
    loop {
        match lookup(&mut buffer) {
            (0, found) => return found,
            (libc::ERANGE, _) if buffer.len() < MAX_ENTRY_BUFFER_BYTES => {
                buffer.resize(buffer.len() * 2, 0);
            }
            _ => return None,
        }
    }
}

#[cfg(unix)]
fn c_bytes(value: *const libc::c_char) -> Vec<u8> {
    if value.is_null() {
        return Vec::new();
    }
    unsafe { CStr::from_ptr(value) }.to_bytes().to_vec()
}

#[cfg(unix)]
fn c_bytes_list(mut list: *mut *mut libc::c_char) -> Vec<Vec<u8>> {
    let mut items = Vec::new();
    if list.is_null() {
        return items;
    }
    loop {
        let item = unsafe { *list };
        if item.is_null() {
            return items;
        }
        items.push(c_bytes(item));
        list = unsafe { list.add(1) };
    }
}

/// Clears errno so the account walk can tell its end from a failure.
/// Where errno cannot be reached the walk is refused.
#[cfg(unix)]
fn clear_errno() -> bool {
    #[cfg(target_os = "linux")]
    let errno = unsafe { libc::__errno_location() };
    #[cfg(target_os = "macos")]
    let errno = unsafe { libc::__error() };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let errno: *mut libc::c_int = std::ptr::null_mut();
    if errno.is_null() {
        return false;
    }
    unsafe { *errno = 0 };
    true
}

#[cfg(windows)]
pub(crate) trait AccountDirectory {
    fn another_can_sign_in(&self) -> bool;
}
#[cfg(windows)]
impl AccountDirectory for SystemAccounts {
    fn another_can_sign_in(&self) -> bool {
        hmux_local_platform::other_accounts::another_account_can_sign_in().unwrap_or(true)
    }
}

/// Windows keeps no private group per person, so its access list says who else
/// may write. A folder outside the person's profile, as on a second drive, lets
/// every account of the computer write; that is nobody else where no other
/// account can sign in. Where Windows doesn't tell, somebody can.
#[cfg(windows)]
pub(crate) fn writable_only_by_owner(entry: &Entry, accounts: &impl AccountDirectory) -> bool {
    !entry.others_may_write() || !accounts.another_can_sign_in()
}

/// No account database lookup here yet. An environment override cannot
/// prove a disposable team test home is outside the person's real home.
#[cfg(windows)]
pub(crate) fn account_home() -> Option<PathBuf> {
    None
}

#[cfg(all(test, unix))]
pub(crate) mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use tempfile::tempdir;

    use super::*;

    /// An account database holding one owner and the group under test.
    #[derive(Clone)]
    pub(crate) struct Accounts {
        uid: u32,
        gid: u32,
        owner: Option<Account>,
        group: Option<Group>,
        primary_group_holders: Option<Vec<u32>>,
    }

    impl Accounts {
        /// `gid` is the private group of the owner `uid`.
        pub(crate) fn private_group(uid: u32, gid: u32) -> Self {
            Self {
                uid,
                gid,
                owner: Some(Account {
                    name: b"owner".to_vec(),
                    primary_gid: gid,
                }),
                group: Some(Group {
                    name: b"owner".to_vec(),
                    members: Vec::new(),
                }),
                primary_group_holders: Some(vec![uid]),
            }
        }

        /// `gid` is the owner's primary group, and a teammate is listed in it.
        pub(crate) fn shared_group(uid: u32, gid: u32) -> Self {
            let mut accounts = Self::private_group(uid, gid);
            accounts.group.as_mut().unwrap().members = vec![b"teammate".to_vec()];
            accounts
        }
    }

    impl AccountDirectory for Accounts {
        fn account(&self, uid: u32) -> Option<Account> {
            self.owner.clone().filter(|_| uid == self.uid)
        }

        fn group(&self, gid: u32) -> Option<Group> {
            self.group.clone().filter(|_| gid == self.gid)
        }

        fn primary_group_holders(&self, gid: u32) -> Option<Vec<u32>> {
            self.primary_group_holders
                .clone()
                .filter(|_| gid == self.gid)
        }
    }

    /// Fails any lookup, for permission bits that need none.
    struct Unreachable;

    impl AccountDirectory for Unreachable {
        fn account(&self, _uid: u32) -> Option<Account> {
            panic!("account looked up");
        }

        fn group(&self, _gid: u32) -> Option<Group> {
            panic!("group looked up");
        }

        fn primary_group_holders(&self, _gid: u32) -> Option<Vec<u32>> {
            panic!("accounts walked");
        }
    }

    #[test]
    fn accepts_only_the_owners_private_group() {
        let (uid, gid) = (1000, 1000);
        let private = Accounts::private_group(uid, gid);
        assert!(is_owner_private_group(&private, uid, gid));
        assert!(!is_owner_private_group(&private, 1001, gid));

        let mut listed_owner = private.clone();
        listed_owner.group.as_mut().unwrap().members = vec![b"owner".to_vec()];
        assert!(is_owner_private_group(&listed_owner, uid, gid));

        let mut teammate_primary = private.clone();
        teammate_primary.primary_group_holders = Some(vec![uid, 1001]);
        let mut shared_name = private.clone();
        shared_name.group.as_mut().unwrap().name = b"users".to_vec();
        let mut other_primary = private.clone();
        other_primary.owner.as_mut().unwrap().primary_gid = 100;
        let mut unknown_owner = private.clone();
        unknown_owner.owner = None;
        let mut unknown_group = private.clone();
        unknown_group.group = None;
        let mut unreadable_accounts = private.clone();
        unreadable_accounts.primary_group_holders = None;
        for (shape, accounts) in [
            ("listed teammate", Accounts::shared_group(uid, gid)),
            ("teammate's primary group", teammate_primary),
            ("group not named after the owner", shared_name),
            ("not the owner's primary group", other_primary),
            ("owner not found", unknown_owner),
            ("group not found", unknown_group),
            ("accounts not readable to the end", unreadable_accounts),
        ] {
            assert!(!is_owner_private_group(&accounts, uid, gid), "{shape}");
        }
    }

    #[test]
    fn refuses_write_by_others_and_reads_accounts_only_for_group_write() {
        let fixture = tempdir().unwrap();
        let path = fixture.path().join("folder");
        fs::create_dir(&path).unwrap();
        let metadata = |mode| {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            Entry::at(&path).unwrap()
        };
        assert!(writable_only_by_owner(&metadata(0o755), &Unreachable));
        assert!(writable_only_by_owner(&metadata(0o700), &Unreachable));
        assert!(!writable_only_by_owner(&metadata(0o757), &Unreachable));

        let group_writable = metadata(0o775);
        let (uid, gid) = (
            group_writable.metadata().uid(),
            group_writable.metadata().gid(),
        );
        let private = Accounts::private_group(uid, gid);
        assert!(writable_only_by_owner(&group_writable, &private));
        assert!(!writable_only_by_owner(
            &group_writable,
            &Accounts::shared_group(uid, gid)
        ));
        assert!(!writable_only_by_owner(&metadata(0o777), &private));
    }

    #[test]
    fn reads_the_system_account_database() {
        let root = SystemAccounts.account(0).expect("uid 0 has an account");
        assert_eq!(root.name, b"root");
        let group = SystemAccounts
            .group(root.primary_gid)
            .expect("root's primary group exists");
        assert!(!group.name.is_empty());
        assert!(
            SystemAccounts
                .primary_group_holders(root.primary_gid)
                .expect("the account database reads to its end")
                .contains(&0)
        );
    }
}
