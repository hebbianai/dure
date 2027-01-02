//! Every process on the machine as the OS lists it to this user, and one
//! process's command line, read in this process rather than by running `ps`.
//!
//! macOS lists every process with one `sysctl(KERN_PROC_ALL)`, the call `ps`
//! makes. A command line comes from `KERN_PROCARGS2`, which reads only the
//! person's own processes. Linux reads `/proc`, and Windows takes a snapshot of
//! its process table.

use std::io;

/// One process as listed: what `ps -o pid,ppid,pgid,tpgid` shows of it, and
/// what a command line read later is checked against.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Listed {
    pub(crate) pid: u32,
    pub(crate) parent_pid: u32,
    pub(crate) process_group: i32,
    /// Its terminal's foreground process group, as `ps` shows `tpgid`: 0 on
    /// macOS and -1 on Linux for a process without a terminal.
    pub(crate) foreground_process_group: i32,
    /// Linux lists it, and Windows has none. On macOS `getsid` answers, as it did beside `ps`.
    pub(crate) session_id: Option<u32>,
    /// In [`crate::os::process_start_time`]'s unit, so that a command line
    /// read later is known to be this process's and not a reused pid's.
    pub(crate) start_time: Option<u64>,
    /// The short name the OS keeps, for a process whose command line can't be
    /// read.
    pub(crate) name: String,
    /// Exited and not yet reaped.
    pub(crate) zombie: bool,
}

/// What `ps` shows as the command of a process whose command line can't be
/// read here, from its short `name`.
pub(crate) fn shown_without_command_line(name: &str, zombie: bool) -> String {
    // A process that ended is not in Windows' table.
    #[cfg(windows)]
    let _ = zombie;
    #[cfg(windows)]
    return format!("({name})");
    #[cfg(target_os = "macos")]
    return if zombie {
        "<defunct>".to_owned()
    } else {
        format!("({name})")
    };
    #[cfg(target_os = "linux")]
    if zombie {
        format!("[{name}] <defunct>")
    } else {
        format!("[{name}]")
    }
}

/// Every process listed, as `ps -ax` lists them, at most `limit` of them.
/// The second value says whether there were more, so that a census of a
/// larger table knows it is not complete.
pub(crate) fn list(limit: usize) -> io::Result<(Vec<Listed>, bool)> {
    let mut listed = imp::list(limit.saturating_add(1))?;
    let truncated = listed.len() > limit;
    listed.truncate(limit);
    Ok((listed, truncated))
}

/// Every process listed, by pid alone: for a reader that must not miss one
/// whose entry it cannot make out.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn pids() -> io::Result<Vec<u32>> {
    imp::pids()
}

/// Whether `pid` is shown to run nothing any more: no process has it, or only
/// one that ended and that its parent hasn't collected. `false` when that can't
/// be told.
#[cfg(unix)]
#[must_use]
pub fn process_has_ended(pid: u32) -> bool {
    let Some(asked) = libc::pid_t::try_from(pid).ok().filter(|pid| *pid > 0) else {
        return false;
    };
    // SAFETY: signal 0 sends nothing: it only asks whether the process is there.
    if unsafe { libc::kill(asked, 0) } != 0
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    {
        return true;
    }
    list(usize::MAX).is_ok_and(|(listed, _)| {
        listed
            .iter()
            .any(|process| process.pid == pid && process.zombie)
    })
}

/// One live process's entry in the process table, by pid: what `ps -p` reads,
/// for a process of any user, so none of the rest of it is taken as readable.
/// `None` when the table has no such process or it is a zombie.
#[cfg(target_os = "macos")]
pub(crate) fn table_state(pid: u32) -> io::Result<Option<crate::os::ProcessState>> {
    imp::table_state(pid)
}

/// What `ps -o command=` shows for one of the person's live processes: its
/// arguments joined by spaces. `None` for a process this user can't read, one
/// without arguments, or one that exited.
pub(crate) fn command_line(pid: u32) -> Option<(String, Option<crate::DureWait>)> {
    #[cfg(windows)]
    return imp::command_line(pid).map(|command| (command, None));
    #[cfg(unix)]
    {
        let bytes = crate::os::process_argument_bytes(pid)?;
        let command = imp::command_line(&bytes)?;
        // Use the same bounded read for both observations. Never parse a
        // joined display line as argv, even if it contains a CLI example.
        let wait = if command.contains("wait") || command.contains("turn") {
            crate::os::arguments_from_bytes(&bytes)
                .and_then(|args| crate::DureWait::from_argv(&args))
        } else {
            None
        };
        Some((command, wait))
    }
}

#[cfg(windows)]
pub use super::windows::process_has_ended;

#[cfg(windows)]
#[path = "listing/windows.rs"]
mod imp;

#[cfg(target_os = "macos")]
mod imp {
    use super::Listed;
    use std::io;

    /// `struct kinfo_proc` on 64-bit macOS, and the offsets of the fields read
    /// from it (`<sys/sysctl.h>`, `<sys/proc.h>`). The tests compare what they
    /// give with `ps`.
    const KINFO_PROC_BYTES: usize = 648;
    const P_STARTTIME_SECONDS: usize = 0;
    const P_STARTTIME_MICROSECONDS: usize = 8;
    const P_STAT: usize = 36;
    const P_PID: usize = 40;
    const P_COMM: usize = 243;
    const P_COMM_BYTES: usize = 17;
    const E_PPID: usize = 560;
    const E_PGID: usize = 564;
    const E_TPGID: usize = 576;
    const SSTOP: u8 = 4;
    const SZOMB: u8 = 5;
    /// The largest process table read: about fifty thousand processes.
    const MAX_TABLE_BYTES: usize = 32 * 1024 * 1024;
    /// Tries when processes start between asking the table's size and reading
    /// it.
    const READ_ATTEMPTS: usize = 4;

    pub(super) fn list(limit: usize) -> io::Result<Vec<Listed>> {
        let table = read_table()?;
        Ok(table
            .chunks_exact(KINFO_PROC_BYTES)
            .filter_map(listed)
            // The kernel itself, which `ps -ax` does not show.
            .filter(|process| process.pid != 0)
            .take(limit)
            .collect())
    }

    /// Every process in the table, by pid.
    pub(super) fn pids() -> io::Result<Vec<u32>> {
        let table = read_table()?;
        table
            .chunks_exact(KINFO_PROC_BYTES)
            .map(|entry| listed(entry).map(|process| process.pid))
            .map(|pid| pid.ok_or_else(|| io::Error::other("a process entry cannot be read")))
            .collect()
    }

    pub(super) fn table_state(pid: u32) -> io::Result<Option<crate::os::ProcessState>> {
        let asked = libc::c_int::try_from(pid).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "process id is out of range")
        })?;
        let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, asked];
        let mut entry = [0_u8; KINFO_PROC_BYTES];
        let mut size = entry.len();
        // SAFETY: `size` is the length of `entry`, which the call writes at
        // most `size` bytes into and then sets `size` to: one entry, or none.
        let read = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                mib.len() as libc::c_uint,
                entry.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if read != 0 {
            return Err(io::Error::last_os_error());
        }
        if size != KINFO_PROC_BYTES {
            return Ok(None);
        }
        Ok(listed(&entry)
            .filter(|process| process.pid == pid && !process.zombie)
            .map(|process| crate::os::ProcessState {
                start_time: process.start_time,
                stopped: entry[P_STAT] == SSTOP,
                zombie: false,
                inspectable: false,
            }))
    }

    fn read_table() -> io::Result<Vec<u8>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL];
        for _ in 0..READ_ATTEMPTS {
            let mut size = 0;
            // SAFETY: a size query: no buffer is written.
            let asked = unsafe {
                libc::sysctl(
                    mib.as_mut_ptr(),
                    mib.len() as libc::c_uint,
                    std::ptr::null_mut(),
                    &mut size,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if asked != 0 {
                return Err(io::Error::last_os_error());
            }
            // Room for processes started since the size was asked.
            let room = size
                .saturating_add(size / 8)
                .saturating_add(64 * KINFO_PROC_BYTES);
            if room > MAX_TABLE_BYTES {
                return Err(io::Error::other("the process table is too large to read"));
            }
            let mut table = vec![0_u8; room];
            let mut size = room;
            // SAFETY: `size` is the length of `table`, which the call writes
            // at most `size` bytes into and then sets `size` to.
            let read = unsafe {
                libc::sysctl(
                    mib.as_mut_ptr(),
                    mib.len() as libc::c_uint,
                    table.as_mut_ptr().cast(),
                    &mut size,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if read == 0 {
                table.truncate(size.min(room));
                return Ok(table);
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ENOMEM) {
                return Err(error);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::WouldBlock,
            "the process table kept growing while it was read",
        ))
    }

    fn listed(entry: &[u8]) -> Option<Listed> {
        let pid = u32::try_from(i32_at(entry, P_PID)).ok()?;
        let seconds = u64::try_from(i64_at(entry, P_STARTTIME_SECONDS)).ok();
        let microseconds = u64::try_from(i32_at(entry, P_STARTTIME_MICROSECONDS)).ok();
        let name = &entry[P_COMM..P_COMM + P_COMM_BYTES];
        let name = &name[..name
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(name.len())];
        Some(Listed {
            pid,
            parent_pid: u32::try_from(i32_at(entry, E_PPID)).unwrap_or(0),
            process_group: i32_at(entry, E_PGID),
            foreground_process_group: i32_at(entry, E_TPGID),
            session_id: None,
            // The unit of `process_start_time`, from the same clock.
            start_time: seconds
                .zip(microseconds)
                .and_then(|(seconds, microseconds)| {
                    seconds.checked_mul(1_000_000)?.checked_add(microseconds)
                })
                .filter(|start| *start != 0),
            name: String::from_utf8_lossy(name).into_owned(),
            zombie: entry[P_STAT] == SZOMB,
        })
    }

    fn i32_at(entry: &[u8], offset: usize) -> i32 {
        i32::from_ne_bytes(entry[offset..offset + 4].try_into().expect("four bytes"))
    }

    fn i64_at(entry: &[u8], offset: usize) -> i64 {
        i64::from_ne_bytes(entry[offset..offset + 8].try_into().expect("eight bytes"))
    }

    /// `KERN_PROCARGS2` holds the argument count, the executable path and its
    /// NUL padding, then the arguments and the environment.
    pub(super) fn command_line(bytes: &[u8]) -> Option<String> {
        // Fewer arguments than counted is not read.
        let arguments: Vec<_> = crate::os::procargs2(bytes)?
            .arguments
            .iter()
            .map(|argument| String::from_utf8_lossy(argument))
            .collect();
        (!arguments.is_empty()).then(|| arguments.join(" "))
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Listed;
    use std::fs;
    use std::io::{self, Read as _};

    /// A `/proc/<pid>/stat` line is well under this.
    const MAX_STAT_BYTES: u64 = 4096;

    /// Every process `/proc` shows this user, by pid.
    pub(super) fn pids() -> io::Result<Vec<u32>> {
        let mut pids = Vec::new();
        for entry in fs::read_dir("/proc")? {
            let name = entry?.file_name();
            pids.extend(name.to_str().and_then(|name| name.parse::<u32>().ok()));
        }
        Ok(pids)
    }

    pub(super) fn list(limit: usize) -> io::Result<Vec<Listed>> {
        let mut listed = Vec::new();
        for pid in pids()? {
            if listed.len() >= limit {
                break;
            }
            // A process that exits while the table is read is not in it.
            if let Some(process) = stat_of(pid) {
                listed.push(process);
            }
        }
        Ok(listed)
    }

    fn stat_of(pid: u32) -> Option<Listed> {
        let mut stat = Vec::new();
        fs::File::open(format!("/proc/{pid}/stat"))
            .ok()?
            .take(MAX_STAT_BYTES)
            .read_to_end(&mut stat)
            .ok()?;
        // The kernel cuts a name at 15 bytes, which can be inside a character.
        parse_stat(pid, &String::from_utf8_lossy(&stat))
    }

    /// `pid (name) state ppid pgrp session tty_nr tpgid ...`, with the start
    /// time as the 22nd field. The name may hold spaces and parentheses.
    pub(super) fn parse_stat(pid: u32, stat: &str) -> Option<Listed> {
        let (head, fields) = stat.rsplit_once(')')?;
        let name = head.split_once('(')?.1;
        let fields: Vec<&str> = fields.split_whitespace().collect();
        let number = |index: usize| fields.get(index)?.parse::<i64>().ok();
        Some(Listed {
            pid,
            parent_pid: u32::try_from(number(1)?).ok()?,
            process_group: i32::try_from(number(2)?).ok()?,
            session_id: u32::try_from(number(3)?).ok(),
            foreground_process_group: i32::try_from(number(5)?).ok()?,
            start_time: fields
                .get(19)
                .and_then(|start| start.parse::<u64>().ok())
                .filter(|start| *start != 0),
            name: name.to_owned(),
            zombie: fields.first() == Some(&"Z"),
        })
    }

    /// `/proc/<pid>/cmdline`: each argument ended by a NUL. `ps` shows a
    /// control character as `?`.
    pub(super) fn command_line(bytes: &[u8]) -> Option<String> {
        let arguments = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        (!arguments.is_empty()).then(|| {
            String::from_utf8_lossy(arguments)
                .chars()
                .map(|character| match character {
                    '\0' => ' ',
                    character if character.is_control() => '?',
                    character => character,
                })
                .collect()
        })
    }
}

#[cfg(all(test, unix))]
mod tests;
