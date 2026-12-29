#[cfg(unix)]
use std::ffi::{CStr, OsString};
#[cfg(unix)]
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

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

/// Runs a reentrant database lookup, growing its buffer while it reports
/// `ERANGE`.
#[cfg(unix)]
pub(super) fn with_entry_buffer<T>(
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
pub(super) fn c_bytes(value: *const libc::c_char) -> Vec<u8> {
    if value.is_null() {
        return Vec::new();
    }
    unsafe { CStr::from_ptr(value) }.to_bytes().to_vec()
}

/// No account database lookup here yet. An environment override cannot
/// prove a disposable team test home is outside the person's real home.
#[cfg(windows)]
pub(crate) fn account_home() -> Option<PathBuf> {
    None
}
