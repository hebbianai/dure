//! Ends this process once the process that started it is gone.

/// How often a parent that can not be waited on is looked at.
#[cfg(unix)]
const LOOK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// Watches the parent this process has now, for as long as this process runs.
/// Call it first: a parent that is gone already can not always be told from the
/// one that took its place.
pub fn exit_with() -> std::io::Result<()> {
    #[cfg(unix)]
    let gone = {
        let parent = std::os::unix::process::parent_id();
        // Process 1 starts no helper worker or hook; it takes in what a dead
        // parent left behind.
        if parent == 1 {
            std::process::exit(1);
        }
        // An orphan gets another parent, whichever that is.
        move || {
            while std::os::unix::process::parent_id() == parent {
                std::thread::sleep(LOOK_INTERVAL);
            }
        }
    };
    #[cfg(windows)]
    let gone = match windows::parent()? {
        windows::Parent::Running(process) => move || windows::wait_until_gone(&process),
        windows::Parent::Gone => std::process::exit(1),
    };
    std::thread::Builder::new()
        .name("parent-process".into())
        .spawn(move || {
            gone();
            std::process::exit(1);
        })?;
    Ok(())
}

#[cfg(windows)]
mod windows {
    use std::io;
    use std::mem::size_of;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessTimes, INFINITE, OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    pub(super) enum Parent {
        Running(OwnedHandle),
        Gone,
    }

    pub(super) fn parent() -> io::Result<Parent> {
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let raw = unsafe { OpenProcess(access, 0, parent_id()?) };
        if raw.is_null() {
            let error = io::Error::last_os_error();
            // No process has that id any more.
            return if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                Ok(Parent::Gone)
            } else {
                Err(error)
            };
        }
        let process = unsafe { OwnedHandle::from_raw_handle(raw) };
        // Windows keeps the id of a parent that is gone and may give it to
        // another process, which then started after this one.
        let started = created(process.as_raw_handle())?;
        let took_its_id = started > created(unsafe { GetCurrentProcess() })?;
        Ok(if took_its_id {
            Parent::Gone
        } else {
            Parent::Running(process)
        })
    }

    pub(super) fn wait_until_gone(process: &OwnedHandle) {
        unsafe { WaitForSingleObject(process.as_raw_handle(), INFINITE) };
    }

    fn parent_id() -> io::Result<u32> {
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let own_id = std::process::id();
        let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &raw mut entry) };
        while found != 0 {
            if entry.th32ProcessID == own_id {
                return Ok(entry.th32ParentProcessID);
            }
            found = unsafe { Process32NextW(snapshot.as_raw_handle(), &raw mut entry) };
        }
        Err(io::Error::other("this process is not in the process list"))
    }

    fn created(process: std::os::windows::io::RawHandle) -> io::Result<u64> {
        let mut creation = FILETIME::default();
        let mut other = [FILETIME::default(); 3];
        let [exit, kernel, user] = &mut other;
        if unsafe { GetProcessTimes(process, &raw mut creation, exit, kernel, user) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
    }
}
