//! Every process on a Windows machine, from one snapshot of its process table
//! (Tool Help), and one process's command line.

use super::Listed;
use crate::os::{process_argv, process_start_time};
use std::collections::HashMap;
use std::io;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use windows_sys::Win32::Foundation::{ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

pub(super) fn list(limit: usize) -> io::Result<Vec<Listed>> {
    let mut listed = snapshot()?;
    forget_ended_parents(&mut listed);
    listed.truncate(limit);
    Ok(listed)
}

/// Windows keeps the number of the process that started another also after
/// that one ended, and gives numbers out again. A parent that started later
/// than its child is another process with the same number.
fn forget_ended_parents(listed: &mut [Listed]) {
    let started: HashMap<u32, Option<u64>> = listed
        .iter()
        .map(|process| (process.pid, process.start_time))
        .collect();
    for process in listed {
        let is_parent = match (started.get(&process.parent_pid), process.start_time) {
            (None, _) => false,
            (Some(Some(parent)), Some(child)) => *parent <= child,
            (Some(_), _) => true,
        };
        if !is_parent {
            process.parent_pid = 0;
        }
    }
}

/// One of this user's live processes, as its command: the program by its file
/// name, as its path may hold spaces, then its arguments.
pub(super) fn command_line(pid: u32) -> Option<(String, Option<crate::DureWait>)> {
    let mut arguments = process_argv(pid)?;
    let wait = crate::DureWait::from_argv(&arguments);
    let program = arguments.first_mut()?;
    *program = program_name(program).to_owned();
    Some((arguments.join(" "), wait))
}

fn program_name(path: &str) -> &str {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let stem = name.len().saturating_sub(".exe".len());
    match name.get(stem..) {
        Some(end) if stem > 0 && end.eq_ignore_ascii_case(".exe") => &name[..stem],
        _ => name,
    }
}

fn snapshot() -> io::Result<Vec<Listed>> {
    // SAFETY: the call takes no pointers.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle is open and nothing else closes it.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut listed = Vec::new();
    // SAFETY: the snapshot is open and `entry` is writable and knows its size.
    let mut read = unsafe { Process32FirstW(snapshot.as_raw_handle(), &raw mut entry) };
    while read != 0 {
        // Number 0 is the processor's idle time, not a process.
        if entry.th32ProcessID != 0 {
            let name = entry.szExeFile.split(|unit| *unit == 0).next();
            listed.push(Listed {
                pid: entry.th32ProcessID,
                parent_pid: entry.th32ParentProcessID,
                // Windows has neither process groups nor sessions. No process
                // is a terminal's foreground one, and all share one session.
                process_group: 0,
                foreground_process_group: -1,
                session_id: Some(0),
                // None for a process this user may not open, whose command
                // line is then not read.
                start_time: process_start_time(entry.th32ProcessID),
                name: program_name(&String::from_utf16_lossy(name.unwrap_or_default())).to_owned(),
                zombie: false,
            });
        }
        // SAFETY: as above.
        read = unsafe { Process32NextW(snapshot.as_raw_handle(), &raw mut entry) };
    }
    let end = io::Error::last_os_error();
    if end.raw_os_error() != i32::try_from(ERROR_NO_MORE_FILES).ok() {
        return Err(end);
    }
    Ok(listed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, parent_pid: u32, start_time: Option<u64>) -> Listed {
        Listed {
            pid,
            parent_pid,
            process_group: 0,
            foreground_process_group: -1,
            session_id: Some(0),
            start_time,
            name: String::new(),
            zombie: false,
        }
    }

    #[test]
    fn a_number_given_out_again_is_no_parent() {
        let mut listed = [
            process(8, 4, Some(10)),
            process(12, 8, Some(20)),
            // 20 started after 16, and 24 is gone.
            process(16, 20, Some(5)),
            process(20, 8, Some(30)),
            process(28, 24, Some(40)),
            // Started by a process this user may not open.
            process(4, 0, None),
        ];
        forget_ended_parents(&mut listed);
        let parents: Vec<_> = listed
            .iter()
            .map(|process| (process.pid, process.parent_pid))
            .collect();
        assert_eq!(
            parents,
            [(8, 4), (12, 8), (16, 0), (20, 8), (28, 0), (4, 0)]
        );
    }

    #[test]
    fn a_program_shows_by_its_file_name() {
        assert_eq!(program_name(r"C:\Program Files\nodejs\node.exe"), "node");
        assert_eq!(program_name("C:/tools/Claude.EXE"), "Claude");
        assert_eq!(program_name("codex"), "codex");
        assert_eq!(program_name(".exe"), ".exe");
        assert_eq!(program_name("한글.exe"), "한글");
    }

    #[test]
    fn this_process_is_listed_under_the_one_that_started_it() {
        let listed = list(usize::MAX).unwrap();
        let own = listed
            .iter()
            .find(|process| process.pid == std::process::id())
            .unwrap();
        assert_eq!(own.start_time, process_start_time(own.pid));
        assert!(own.start_time.is_some());
        assert!(listed.iter().any(|process| process.pid == own.parent_pid));
        let (command, _) = command_line(own.pid).unwrap();
        assert!(command.starts_with(&own.name), "{command} {}", own.name);
        assert_eq!(list(3).unwrap().len(), 3);
    }
}
