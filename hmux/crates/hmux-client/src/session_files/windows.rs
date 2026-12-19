//! On Windows no copy of a terminal's files reaches its server yet, so they
//! are refused while `ssh.exe` runs in the terminal: the path of a file on
//! this computer names nothing on the other one. SSH that runs inside WSL is
//! no Windows process and is not seen.

use super::Fence;
use crate::windows_process_generation::{ProcessHandle, process_object_disappeared};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE, RtlNtStatusToDosError,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

/// OpenSSH's client, in Windows' own copy and in the one Git brings.
const SSH_EXECUTABLE: &str = "ssh.exe";
/// `ProcessConsoleHostProcess`, which `windows-sys` does not name.
const PROCESS_CONSOLE_HOST_PROCESS: PROCESSINFOCLASS = 49;
/// The bits of a console host's answer that are flags. Windows gives out
/// process ids in multiples of four.
const CONSOLE_HOST_FLAGS: usize = 3;

/// The staged paths themselves while the terminal runs no SSH. Nothing is
/// copied anywhere, so there is nothing to ask `_wanted` before.
pub(super) fn route(
    fence: &Fence<'_>,
    paths: Vec<String>,
    _wanted: impl Fn() -> bool,
) -> Result<Vec<String>, String> {
    let runs_ssh = terminal_runs(fence.terminal_process_id(), SSH_EXECUTABLE);
    // Process ids are reused, so the terminal's was its own only if its
    // process is still the same one.
    fence.check()?;
    if runs_ssh.map_err(|error| format!("session_file_process_unavailable: {error}"))? {
        return Err("session_file_ssh_transfer_unsupported".into());
    }
    Ok(paths)
}

/// Whether a program of this name runs in the terminal `terminal_process_id`
/// was started in, which is to be attached to the same console. A program that
/// a tool in the terminal starts with a hidden console of its own, as an
/// agent's `git fetch` starts `ssh`, does not count. One started into the
/// background of the same console, such as a tunnel, does: Windows has no
/// foreground process group to tell it from the program in front.
fn terminal_runs(terminal_process_id: u32, executable: &str) -> io::Result<bool> {
    let candidates = processes_named(executable)?;
    if candidates.is_empty() {
        return Ok(false);
    }
    let console = console_host(terminal_process_id)?
        .ok_or_else(|| io::Error::other("the terminal's process has no console"))?;
    for process_id in candidates {
        if console_host(process_id)? == Some(console) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The process that hosts the console a process is attached to. `None` for a
/// process without one, one that has ended, and one this account may not open,
/// which is another account's and so in none of this account's terminals.
fn console_host(process_id: u32) -> io::Result<Option<usize>> {
    let process = match ProcessHandle::open(process_id) {
        Ok(process) => process,
        Err(error)
            if process_object_disappeared(&error)
                || error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut host = 0_usize;
    let status = unsafe {
        NtQueryInformationProcess(
            process.raw(),
            PROCESS_CONSOLE_HOST_PROCESS,
            (&raw mut host).cast(),
            size_of::<usize>() as u32,
            std::ptr::null_mut(),
        )
    };
    if status < 0 {
        return Err(io::Error::from_raw_os_error(unsafe {
            RtlNtStatusToDosError(status) as i32
        }));
    }
    Ok(Some(host & !CONSOLE_HOST_FLAGS).filter(|host| *host != 0))
}

/// The running processes of one executable name, whoever started them.
fn processes_named(executable: &str) -> io::Result<Vec<u32>> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    let mut listed = unsafe { Process32FirstW(snapshot.as_raw_handle(), &raw mut entry) };
    while listed != 0 {
        let name = entry.szExeFile.split(|unit| *unit == 0).next();
        if name.is_some_and(|name| String::from_utf16_lossy(name).eq_ignore_ascii_case(executable))
        {
            found.push(entry.th32ProcessID);
        }
        listed = unsafe { Process32NextW(snapshot.as_raw_handle(), &raw mut entry) };
    }
    let end = io::Error::last_os_error();
    if end.raw_os_error() != Some(ERROR_NO_MORE_FILES as i32) {
        return Err(end);
    }
    Ok(found)
}
