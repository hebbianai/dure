//! The input, output and error handles this process got from the one that
//! started it.

use std::io;

use windows_sys::Win32::Foundation::{
    HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};

/// Keeps the programs this process starts from getting these handles besides
/// the ones chosen for them. A program that outlives this process would hold
/// them open, and whoever reads this process's output would wait for it.
///
/// # Errors
///
/// Windows refuses to change one of the handles.
pub fn keep_from_children() -> io::Result<()> {
    for standard in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: asks for a handle this process has, and only reads its value.
        let handle = unsafe { GetStdHandle(standard) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            continue;
        }
        // SAFETY: the handle belongs to this process; only its flag changes.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
