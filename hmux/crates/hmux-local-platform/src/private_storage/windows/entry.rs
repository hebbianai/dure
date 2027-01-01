//! What one open file or folder is, read through its handle: which entry,
//! whose, and who else may open it.
//!
//! Unlike [`super::validate_directory`], which takes only what this product
//! made, an entry inherited from a private folder counts here too: a provider
//! writes its own files into the folder this product made for it.

use super::{
    PathOwner, SecurityInfo, StorageError, administrators_sid, current_sids, owner_of,
    well_known_sid,
};
use crate::windows_security::{
    OwnedSid, PrivateSecurityDescriptor, WindowsSecurityError, copy_sid,
};
use std::ffi::{OsString, c_void};
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, GENERIC_ALL, GENERIC_READ, GENERIC_WRITE};
use windows_sys::Win32::Security::Authorization::{
    SE_FILE_OBJECT, SetNamedSecurityInfoW, SetSecurityInfo,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
    GetSecurityDescriptorDacl, INHERIT_ONLY_ACE, INHERITED_ACE, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSID, WinCreatorOwnerRightsSid, WinCreatorOwnerSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_APPEND_DATA, FILE_BASIC_INFO, FILE_DELETE_CHILD,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES,
    FILE_READ_DATA, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, FileBasicInfo,
    FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
    GetFinalPathNameByHandleW, GetVolumeInformationByHandleW, READ_CONTROL, VOLUME_NAME_NT,
    WRITE_DAC, WRITE_OWNER,
};
use windows_sys::Win32::System::SystemServices::{
    ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE, FILE_PERSISTENT_ACLS,
};

/// Who may open an entry, as its access list says.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EntryAccess {
    /// This account, the system and the Administrators group alone. Every
    /// file in a person's own folder names the group, and leaving it out keeps
    /// nobody out: it can take any file over, as root can elsewhere.
    OwnerOnly,
    /// Others too, or anyone, as an entry without a list.
    Others,
    /// Its drive keeps no access lists (exFAT, some network drives), so
    /// anyone may.
    NoAccessLists,
}

/// What [`entry_facts`] read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntryFacts {
    /// Its volume and its number there: the same for two names of one file.
    pub volume: u64,
    pub file: u128,
    /// The 64-bit number that older programs know it by. NTFS has the same in
    /// `file`, and other drives may give one number to two files.
    pub index: u64,
    /// How many names it has.
    pub links: u32,
    pub owner: PathOwner,
    pub access: EntryAccess,
    /// Whether it takes nothing from the list of the folder it is in, now or
    /// when that list changes.
    pub own_list: bool,
    /// Whether anyone may change it, or who may, besides those of
    /// [`EntryAccess::OwnerOnly`] and Windows' own installer.
    pub others_may_write: bool,
    /// [`Self::others_may_write`], or what is in it by a rule of its own that is
    /// only for that. Windows' stand-ins for whoever makes an entry don't count.
    pub others_may_write_inside: bool,
    /// Whether anyone else may read or change it, or what is made in it later.
    /// Of a folder a person chose: rights that do neither, and Windows' stand-ins
    /// for whoever owns or makes an entry, don't count.
    pub others_may_open: bool,
    /// When anything about it last changed, its name or its access list too, in
    /// steps of 100 nanoseconds from the year 1601 on.
    pub changed: i64,
}

/// Opens the entry at `path`, a file, a folder or a link itself, only to read
/// what it is with [`entry_facts`] and [`File::metadata`].
pub fn open_entry(path: &Path) -> Result<File, StorageError> {
    let handle = super::open_path_handle(
        path,
        FILE_READ_ATTRIBUTES | READ_CONTROL,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        "open an entry",
    )?;
    // SAFETY: ownership of this valid handle moves from OwnedHandle to File.
    Ok(unsafe { File::from_raw_handle(handle.into_raw()) })
}

/// [`open_entry`], also with the right to change its owner through
/// [`own_entry`]. An access list that gives this account full access has it.
pub fn open_entry_to_own(path: &Path) -> Result<File, StorageError> {
    let handle = super::open_path_handle(
        path,
        FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_OWNER,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        "open an entry to own it",
    )?;
    // SAFETY: ownership of this valid handle moves from OwnedHandle to File.
    Ok(unsafe { File::from_raw_handle(handle.into_raw()) })
}

/// Makes this account the owner of what `file`, from [`open_entry_to_own`], has
/// open. Nothing else about it changes, and it takes no administrator's rights.
/// `path` is only named in an error.
pub fn own_entry(path: &Path, file: &File) -> Result<(), StorageError> {
    let (current, _) = current_sids(path)?;
    // SAFETY: the handle is live and was opened to change its owner, and the
    // SID outlives the call.
    let result = unsafe {
        SetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION,
            current.as_ptr(),
            null_mut(),
            null_mut(),
            null_mut(),
        )
    };
    if result == ERROR_SUCCESS {
        return Ok(());
    }
    let source = io::Error::from_raw_os_error(i32::try_from(result).unwrap_or(i32::MAX));
    Err(StorageError::io("own an entry", path, source))
}

/// [`open_entry`], also with the right to change who may open it through
/// [`close_entry`].
pub fn open_entry_to_close(path: &Path) -> Result<File, StorageError> {
    let handle = super::open_path_handle(
        path,
        FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        "open an entry to close it",
    )?;
    // SAFETY: ownership of this valid handle moves from OwnedHandle to File.
    Ok(unsafe { File::from_raw_handle(handle.into_raw()) })
}

/// Lets only this account and the system open what `file`, from
/// [`open_entry_to_close`], has open at `path`, whatever the folder it is in
/// says. What is in a folder takes the same over from it, and keeps entries of
/// its own.
pub fn close_entry(path: &Path, file: &File) -> Result<(), StorageError> {
    let refused = |error: WindowsSecurityError| {
        StorageError::io("make a private access list", path, error.into_io())
    };
    let folder = file
        .metadata()
        .map_err(|error| StorageError::io("inspect an open entry", path, error))?
        .is_dir();
    let private = if folder {
        PrivateSecurityDescriptor::for_directories()
    } else {
        PrivateSecurityDescriptor::new()
    }
    .map_err(refused)?;
    let (mut present, mut defaulted) = (0, 0);
    let mut list = null_mut();
    // SAFETY: the descriptor is live, and the three values are writable.
    if unsafe {
        GetSecurityDescriptorDacl(
            private.as_ptr(),
            &raw mut present,
            &raw mut list,
            &raw mut defaulted,
        )
    } == 0
        || present == 0
        || list.is_null()
    {
        return Err(last_error("read a private access list", path));
    }
    let what = DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION;
    let result = if folder {
        // Windows hands a new list down to what is inside only by path.
        let encoded = super::wide_path(path)?;
        let hand_down = || {
            // SAFETY: the path is NUL-terminated and lives as long as the
            // call, and so does the list, a part of the descriptor.
            unsafe {
                SetNamedSecurityInfoW(
                    encoded.as_ptr(),
                    SE_FILE_OBJECT,
                    what,
                    null_mut(),
                    null_mut(),
                    list,
                    null_mut(),
                )
            }
        };
        // It changes the folder itself last. What somebody makes inside
        // meanwhile takes the old list over, which the second time ends.
        match hand_down() {
            ERROR_SUCCESS => hand_down(),
            refused => refused,
        }
    } else {
        // SAFETY: the handle is live and was opened to change its list, which
        // outlives the call as part of the descriptor.
        unsafe {
            SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                what,
                null_mut(),
                null_mut(),
                list,
                null_mut(),
            )
        }
    };
    if result != ERROR_SUCCESS {
        let source = io::Error::from_raw_os_error(i32::try_from(result).unwrap_or(i32::MAX));
        return Err(StorageError::io("close an entry", path, source));
    }
    let now = entry_facts(path, file)?;
    if now.own_list && now.access == EntryAccess::OwnerOnly {
        return Ok(());
    }
    Err(StorageError::io(
        "close an entry",
        path,
        io::Error::other("another entry took its place"),
    ))
}

/// Gives what `file`, from [`open_entry_to_close`], has open a list of its own
/// that says what its list says now. A file moved in from another folder keeps
/// what that one gave others only until its new folder's list changes; after
/// this it stays. `path` is only named in an error.
pub fn keep_entry_access(path: &Path, file: &File) -> Result<(), StorageError> {
    let security = SecurityInfo::read(path, file.as_raw_handle(), DACL_SECURITY_INFORMATION)?;
    if security.dacl.is_null() {
        return Err(StorageError::io(
            "keep an entry's access list",
            path,
            io::Error::other("it has none, so anyone may change it"),
        ));
    }
    // SAFETY: the list is non-null and belongs to the live descriptor.
    let size = usize::from(unsafe { (*security.dacl).AclSize });
    // A list has to begin at a multiple of four.
    let mut list = vec![0_u32; size.div_ceil(size_of::<u32>())];
    // SAFETY: both are valid for `size` bytes and don't overlap.
    unsafe {
        std::ptr::copy_nonoverlapping(
            security.dacl.cast::<u8>(),
            list.as_mut_ptr().cast::<u8>(),
            size,
        );
    }
    let list = list.as_mut_ptr().cast::<ACL>();
    let inherited = u8::try_from(INHERITED_ACE).expect("ACE flag fits u8");
    // SAFETY: the copy is a whole list.
    let count = unsafe { (*list).AceCount };
    for index in 0..u32::from(count) {
        let mut raw = null_mut();
        // SAFETY: `index` is below the list's count and `raw` is writable.
        if unsafe { GetAce(list, index, &raw mut raw) } == 0 || raw.is_null() {
            return Err(last_error("read an entry's access list", path));
        }
        // SAFETY: GetAce returned an entry inside the copy, which is writable.
        unsafe { (*raw.cast::<ACE_HEADER>()).AceFlags &= !inherited };
    }
    // SAFETY: the handle is live and was opened to change its list, and the
    // copy outlives the call.
    let result = unsafe {
        SetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            list,
            null_mut(),
        )
    };
    if result == ERROR_SUCCESS {
        return Ok(());
    }
    let source = io::Error::from_raw_os_error(i32::try_from(result).unwrap_or(i32::MAX));
    Err(StorageError::io(
        "keep an entry's access list",
        path,
        source,
    ))
}

/// The path the system has for an open file or folder, with every link on the
/// way resolved. It starts with the device, so it is for comparing only.
/// `path` is only named in an error.
pub fn final_path(path: &Path, file: &File) -> Result<PathBuf, StorageError> {
    let mut buffer = vec![0_u16; 512];
    loop {
        // SAFETY: the handle is live and the buffer is writable for the length
        // given.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                buffer.as_mut_ptr(),
                u32::try_from(buffer.len()).expect("a path's length fits u32"),
                VOLUME_NAME_NT,
            )
        } as usize;
        if length == 0 {
            return Err(last_error("read an open entry's path", path));
        }
        // One that fits is counted without its end, a longer one with it.
        if length < buffer.len() {
            buffer.truncate(length);
            return Ok(OsString::from_wide(&buffer).into());
        }
        buffer.resize(length + 1, 0);
    }
}

/// The facts of an open file or folder, whose handle may read its security
/// (`READ_CONTROL`, which reading or writing includes). `path` is only named
/// in an error.
pub fn entry_facts(path: &Path, file: &File) -> Result<EntryFacts, StorageError> {
    let handle: *mut c_void = file.as_raw_handle();
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is live and `information` is writable.
    if unsafe { GetFileInformationByHandle(handle, &raw mut information) } == 0 {
        return Err(last_error("inspect an open entry", path));
    }
    let (volume, number) = file_id(handle).unwrap_or_else(|| {
        // A drive without 128-bit numbers has the 64-bit ones.
        (
            u64::from(information.dwVolumeSerialNumber),
            u128::from(super::file_index(&information)),
        )
    });
    let access_lists = keeps_access_lists(path, handle)?;
    let security = SecurityInfo::read(
        path,
        handle,
        OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
    )?;
    let named = named(path, &security)?;
    Ok(EntryFacts {
        volume,
        file: number,
        index: super::file_index(&information),
        links: information.nNumberOfLinks,
        owner: owner_of(path, security.owner)?,
        access: if !access_lists {
            EntryAccess::NoAccessLists
        } else if named.only_this_account {
            EntryAccess::OwnerOnly
        } else {
            EntryAccess::Others
        },
        own_list: security.has_its_own_list(path)?,
        others_may_write: !access_lists || named.others_may_write,
        others_may_write_inside: !access_lists || named.others_may_write_inside,
        others_may_open: !access_lists || named.others_may_open,
        changed: changed(path, handle)?,
    })
}

fn changed(path: &Path, handle: *mut c_void) -> Result<i64, StorageError> {
    let mut times = FILE_BASIC_INFO::default();
    // SAFETY: the handle is live and `times` is writable for the size given.
    if unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&raw mut times).cast::<c_void>(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(last_error("read when an entry changed", path));
    }
    Ok(times.ChangeTime)
}

fn last_error(operation: &'static str, path: &Path) -> StorageError {
    StorageError::io(operation, path, io::Error::last_os_error())
}

fn file_id(handle: *mut c_void) -> Option<(u64, u128)> {
    let mut id = FILE_ID_INFO::default();
    // SAFETY: the handle is live, and `id` is writable for the size given.
    let read = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&raw mut id).cast::<c_void>(),
            u32::try_from(size_of::<FILE_ID_INFO>()).expect("FILE_ID_INFO size fits u32"),
        )
    };
    (read != 0).then(|| {
        (
            id.VolumeSerialNumber,
            u128::from_le_bytes(id.FileId.Identifier),
        )
    })
}

fn keeps_access_lists(path: &Path, handle: *mut c_void) -> Result<bool, StorageError> {
    let mut flags = 0_u32;
    // SAFETY: the handle is live and `flags` is writable. No name buffer is
    // given, which the call allows.
    if unsafe {
        GetVolumeInformationByHandleW(
            handle,
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &raw mut flags,
            null_mut(),
            0,
        )
    } == 0
    {
        return Err(last_error("inspect an entry's drive", path));
    }
    Ok(flags & FILE_PERSISTENT_ACLS != 0)
}

/// The accounts an access list names.
struct Named {
    /// None but [`EntryAccess::OwnerOnly`]'s.
    only_this_account: bool,
    others_may_write: bool,
    others_may_write_inside: bool,
    others_may_open: bool,
}

impl Named {
    const ANYONE: Self = Self {
        only_this_account: false,
        others_may_write: true,
        others_may_write_inside: true,
        others_may_open: true,
    };
}

/// Every right that changes an entry, what is in it, or who may do so. Who may
/// write only its attributes can still turn an empty folder into a junction.
const WRITES: u32 = FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_ATTRIBUTES
    | FILE_WRITE_EA
    | FILE_DELETE_CHILD
    | DELETE
    | WRITE_DAC
    | WRITE_OWNER
    | GENERIC_WRITE
    | GENERIC_ALL;

/// Every right that reads a file, or the names in a folder.
const READS: u32 = FILE_READ_DATA | GENERIC_READ;

/// The `icacls` line with which the person closes the file at `path`, which
/// `file` has open, to everyone but this account and the system. It is quoted
/// for PowerShell and names accounts by their numbers, which Windows takes in
/// every language.
///
/// # Errors
/// The list can't be read, or holds a kind of entry this does not read, which
/// the command would leave.
pub fn closing_command(path: &Path, file: &File) -> Result<String, StorageError> {
    let failed =
        |error: WindowsSecurityError| StorageError::io("name an account", path, error.into_io());
    let security = SecurityInfo::read(path, file.as_raw_handle(), DACL_SECURITY_INFORMATION)?;
    let (current, system) = current_sids(path)?;
    let (current, system) = (
        current.to_string().map_err(failed)?,
        system.to_string().map_err(failed)?,
    );
    let mut others = std::collections::BTreeSet::new();
    let whole = security.dacl.is_null()
        || each_allowed(path, &security, |sid, _| {
            let sid = copy_sid(sid, "copy an account's number").map_err(failed)?;
            others.insert(sid.to_string().map_err(failed)?);
            Ok(())
        })?;
    if !whole {
        return Err(StorageError::io(
            "read every entry of an access list",
            path,
            std::io::ErrorKind::Unsupported.into(),
        ));
    }
    others.remove(&current);
    others.remove(&system);
    // PowerShell ends such a text at a curly apostrophe too.
    let mut name = path.display().to_string();
    for quote in ['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'] {
        name = name.replace(quote, &format!("{quote}{quote}"));
    }
    let mut command =
        format!("icacls '{name}' /inheritance:r /grant:r '*{current}:F' '*{system}:F'");
    if !others.is_empty() {
        command.push_str(" /remove:g");
        for other in others {
            command.push_str(&format!(" '*{other}'"));
        }
    }
    Ok(command)
}

/// Whom the list gives access. No list at all gives it to everyone.
fn named(path: &Path, security: &SecurityInfo) -> Result<Named, StorageError> {
    if security.dacl.is_null() {
        return Ok(Named::ANYONE);
    }
    let (current, system) = current_sids(path)?;
    let administrators = administrators_sid(path)?;
    let installer = installer_sid(path)?;
    let creator = well_known_sid(WinCreatorOwnerSid, "CREATOR OWNER", path)?;
    let owner = well_known_sid(WinCreatorOwnerRightsSid, "OWNER RIGHTS", path)?;
    let mut named = Named {
        only_this_account: true,
        others_may_write: false,
        others_may_write_inside: false,
        others_may_open: false,
    };
    let whole = each_allowed(path, security, |sid, entry| {
        // SAFETY: both are valid SIDs that outlive the call.
        let is = |known: &OwnedSid| unsafe { EqualSid(sid, known.as_ptr()) != 0 };
        if is(&current) || is(&system) || is(&administrators) {
            return Ok(());
        }
        named.only_this_account = false;
        // One that is only for what is made inside a folder says nothing about
        // the folder itself.
        let applies = u32::from(entry.Header.AceFlags) & INHERIT_ONLY_ACE == 0;
        let writes = entry.Mask & WRITES != 0 && !is(&installer);
        named.others_may_write |= applies && writes;
        named.others_may_write_inside |= writes && (applies || !is(&creator) && !is(&owner));
        named.others_may_open |= entry.Mask & (WRITES | READS) != 0 && !is(&creator) && !is(&owner);
        Ok(())
    })?;
    // A kind this does not read may give access to anyone.
    Ok(if whole { named } else { Named::ANYONE })
}

/// Hands `take` the account and the entry of everything the list, which there
/// has to be, allows. False when it stopped at a kind this does not read.
fn each_allowed(
    path: &Path,
    security: &SecurityInfo,
    mut take: impl FnMut(PSID, &ACCESS_ALLOWED_ACE) -> Result<(), StorageError>,
) -> Result<bool, StorageError> {
    // SAFETY: the list is non-null and belongs to the live descriptor.
    let count = unsafe { (*security.dacl).AceCount };
    for index in 0..u32::from(count) {
        let mut raw = null_mut();
        // SAFETY: `index` is below the list's count and `raw` is writable.
        if unsafe { GetAce(security.dacl, index, &raw mut raw) } == 0 || raw.is_null() {
            return Err(last_error("read an entry's access list", path));
        }
        // SAFETY: GetAce returned an entry inside the list.
        let header = unsafe { &*raw.cast::<ACE_HEADER>() };
        match u32::from(header.AceType) {
            ACCESS_DENIED_ACE_TYPE => continue,
            ACCESS_ALLOWED_ACE_TYPE
                if usize::from(header.AceSize) >= size_of::<ACCESS_ALLOWED_ACE>() => {}
            _ => return Ok(false),
        }
        // SAFETY: the header says this is a whole ACCESS_ALLOWED_ACE, whose
        // SidStart begins the SID that ends it.
        let entry = unsafe { &*raw.cast::<ACCESS_ALLOWED_ACE>() };
        take(std::ptr::from_ref(&entry.SidStart).cast_mut().cast(), entry)?;
    }
    Ok(true)
}

/// Windows' own installer (TrustedInstaller), which may change every program
/// that came with Windows or is installed for all accounts.
fn installer_sid(path: &Path) -> Result<OwnedSid, StorageError> {
    const INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
    crate::windows_security::sid_from_text(INSTALLER)
        .map_err(|error| StorageError::io("name Windows' installer", path, error.into_io()))
}
