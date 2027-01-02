//! One live process on Windows, read through a handle to it. While the handle
//! is open its number names no other process.

use crate::os::ProcessResources;
use std::io;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::time::Duration;
use windows_sys::Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS};
use windows_sys::Win32::Foundation::{
    ERROR_INVALID_PARAMETER, FILETIME, HANDLE, LocalFree, UNICODE_STRING, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Threading::{
    GetProcessHandleCount, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::CommandLineToArgvW;

/// `ProcessCommandLineInformation`, which `windows-sys` does not name: the
/// command line without reading the process's memory (Windows 8.1).
const PROCESS_COMMAND_LINE_INFORMATION: PROCESSINFOCLASS = 60;
/// A command line has at most 32,767 UTF-16 units; its header comes before it.
const COMMAND_LINE_WORDS: usize = (32_768 * 2 + size_of::<UNICODE_STRING>()) / size_of::<u64>() + 1;
/// 100-nanosecond steps between 1601, where a `FILETIME` starts, and 1970.
const UNIX_EPOCH_AS_FILETIME: u64 = 116_444_736_000_000_000;
const FILETIME_STEPS_PER_MILLISECOND: u64 = 10_000;

struct Process(OwnedHandle);

struct Times {
    created: u64,
    cpu: Duration,
}

impl Process {
    fn open(pid: u32) -> io::Result<Self> {
        // SAFETY: the call takes no pointers and returns a handle this owns,
        // or null.
        let handle = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `handle` is open and nothing else closes it.
        Ok(Self(unsafe { OwnedHandle::from_raw_handle(handle) }))
    }

    /// `None` for a process that ended, whose number a handle still holds.
    fn open_running(pid: u32) -> Option<Self> {
        Self::open(pid).ok().filter(|process| !process.has_ended())
    }

    fn raw(&self) -> HANDLE {
        self.0.as_raw_handle()
    }

    fn has_ended(&self) -> bool {
        // SAFETY: the handle is open and may be waited for. No time is waited.
        unsafe { WaitForSingleObject(self.raw(), 0) == WAIT_OBJECT_0 }
    }

    fn times(&self) -> Option<Times> {
        let mut times = [FILETIME::default(); 4];
        let [created, ended, kernel, user] = &mut times;
        // SAFETY: the handle is open and each pointer is to a writable FILETIME.
        if unsafe { GetProcessTimes(self.raw(), created, ended, kernel, user) } == 0 {
            return None;
        }
        let steps = |time: &FILETIME| {
            (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
        };
        let cpu = steps(kernel).checked_add(steps(user))?;
        Some(Times {
            created: Some(steps(created)).filter(|created| *created != 0)?,
            cpu: Duration::from_nanos(cpu.checked_mul(100)?),
        })
    }

    /// The command line as the process was started with it, in UTF-16.
    fn command_line(&self) -> Option<Vec<u16>> {
        // `u64`s, as the answer starts with a UNICODE_STRING.
        let mut answer = vec![0_u64; COMMAND_LINE_WORDS];
        let bytes = size_of_val(answer.as_slice());
        let mut written = 0;
        // SAFETY: `answer` is writable for `bytes` bytes and aligned for the
        // structure the call writes at its start.
        let status = unsafe {
            NtQueryInformationProcess(
                self.raw(),
                PROCESS_COMMAND_LINE_INFORMATION,
                answer.as_mut_ptr().cast(),
                u32::try_from(bytes).ok()?,
                &raw mut written,
            )
        };
        if status < 0 {
            return None;
        }
        // SAFETY: the successful call wrote a UNICODE_STRING at the start.
        let text = unsafe { answer.as_ptr().cast::<UNICODE_STRING>().read() };
        let start = (text.Buffer as usize).checked_sub(answer.as_ptr() as usize)?;
        let end = start.checked_add(usize::from(text.Length))?;
        if text.Length == 0 || start % size_of::<u16>() != 0 || end > bytes {
            return None;
        }
        // SAFETY: the text lies inside `answer`, as checked above, aligned.
        let units = unsafe {
            std::slice::from_raw_parts(text.Buffer, usize::from(text.Length) / size_of::<u16>())
        };
        Some(units.to_vec())
    }
}

#[must_use]
pub fn process_start_time(pid: u32) -> Option<u64> {
    Some(Process::open_running(pid)?.times()?.created)
}

#[must_use]
pub fn process_start_unix_ms(process_start_time: u64) -> Option<u64> {
    Some(process_start_time.checked_sub(UNIX_EPOCH_AS_FILETIME)? / FILETIME_STEPS_PER_MILLISECOND)
}

/// CPU time one live process has used. Windows adds no ended child's to it.
#[must_use]
pub fn process_cpu_time(pid: u32) -> Option<Duration> {
    Some(Process::open_running(pid)?.times()?.cpu)
}

/// The exact arguments of one live process, without the empty ones, as on the
/// other platforms; `None` when they can't be read or are not text.
#[must_use]
pub fn process_argv(pid: u32) -> Option<Vec<String>> {
    let arguments = split(Process::open_running(pid)?.command_line()?)?;
    Some(
        arguments
            .into_iter()
            .filter(|argument| !argument.is_empty())
            .collect(),
    )
}

/// A process's open handles, which also count what is no file. Windows gives
/// the number of its threads only with a list of every thread there is.
#[must_use]
pub fn process_resources(pid: u32) -> ProcessResources {
    let mut handles = 0;
    let read = Process::open_running(pid).is_some_and(|process| {
        // SAFETY: the handle is open and `handles` is writable.
        unsafe { GetProcessHandleCount(process.raw(), &raw mut handles) != 0 }
    });
    ProcessResources {
        open_descriptors: read.then_some(handles),
        threads: None,
    }
}

/// Whether `pid` is shown to run nothing any more. `false` when that can't be
/// told, as for a process of another user.
#[must_use]
pub fn process_has_ended(pid: u32) -> bool {
    match Process::open(pid) {
        Ok(process) => process.has_ended(),
        // What Windows says of a number no process has. Number 0 is the idle
        // process, which can't be opened either.
        Err(error) => {
            pid != 0 && error.raw_os_error() == i32::try_from(ERROR_INVALID_PARAMETER).ok()
        }
    }
}

/// A command line's arguments, split as Windows programs split theirs.
fn split(mut line: Vec<u16>) -> Option<Vec<String>> {
    // `CommandLineToArgvW` answers an empty line with this program's own path.
    if line.is_empty() || line.contains(&0) {
        return None;
    }
    line.push(0);
    let mut count = 0;
    // SAFETY: `line` ends with a NUL. The call returns `count` pointers to
    // NUL-ended strings in one block, or null.
    let block = unsafe { CommandLineToArgvW(line.as_ptr(), &raw mut count) };
    if block.is_null() {
        return None;
    }
    let arguments = (0..usize::try_from(count).unwrap_or(0))
        .map(|index| {
            // SAFETY: `index` is below `count`, and each string ends with a NUL.
            let units = unsafe {
                let start = *block.add(index);
                let length = (0..).take_while(|at| *start.add(*at) != 0).count();
                std::slice::from_raw_parts(start, length)
            };
            String::from_utf16(units).ok()
        })
        .collect();
    // SAFETY: the block is the call's, is freed once and not read after this.
    unsafe { LocalFree(block.cast()) };
    arguments
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    pub(crate) struct Running(pub(crate) Child);

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    const WAITS: &str = "ZZ_WINDOWS_CHILD_WAITS";

    /// Not a test of its own: what [`waiting`] starts.
    #[test]
    fn a_child_waits_for_its_input() {
        if std::env::var_os(WAITS).is_some() {
            let _ = std::io::stdin().read_line(&mut String::new());
        }
    }

    /// `program`, this test program or a copy of it, until it is dropped.
    pub(crate) fn waiting(program: &Path) -> Running {
        Running(
            Command::new(program)
                .args(["a_child_waits_for_its_input", "two words"])
                .env(WAITS, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    #[test]
    fn a_running_process_shows_when_it_started_and_its_arguments() {
        let before = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let child = waiting(&std::env::current_exe().unwrap());
        let pid = child.0.id();
        let started = process_start_time(pid).unwrap();
        assert_eq!(process_start_time(pid), Some(started));
        let started = u128::from(process_start_unix_ms(started).unwrap());
        // The clock steps by up to 16 ms.
        assert!(started + 50 >= before && started < before + 60_000);
        assert_eq!(
            process_argv(pid).unwrap()[1..],
            ["a_child_waits_for_its_input", "two words"]
        );
        assert!(process_cpu_time(pid).is_some());
        assert!(process_resources(pid).open_descriptors.unwrap() > 0);
        assert!(!process_has_ended(pid));
    }

    #[test]
    fn a_cli_wait_is_visible_to_the_sampler_before_arguments_are_joined() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("NODE.EXE");
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let child = Running(
            Command::new(&program)
                .args([
                    r"C:\two words\dure.mjs",
                    "wait",
                    "--exact",
                    "os::windows::tests::a_child_waits_for_its_input",
                ])
                .env(WAITS, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let (_, wait) = crate::os::listing::command_line(child.0.id()).unwrap();
        assert!(crate::DureWait::possible_launcher("NODE"));
        assert_eq!(wait, Some(crate::DureWait::Wait));
    }

    #[test]
    fn a_process_that_ended_is_no_longer_read_while_its_handle_is_open() {
        let mut child = waiting(&std::env::current_exe().unwrap());
        let pid = child.0.id();
        child.0.kill().unwrap();
        child.0.wait().unwrap();
        // `child` still holds its handle, so the number is not given out again.
        assert!(process_has_ended(pid));
        assert_eq!(process_start_time(pid), None);
        assert_eq!(process_argv(pid), None);
    }

    #[test]
    fn a_process_that_cannot_be_opened_is_not_taken_as_ended() {
        // The system's own process.
        assert!(!process_has_ended(4));
        assert!(!process_has_ended(0));
    }

    #[test]
    fn a_command_line_is_split_as_programs_split_it() {
        let line = |text: &str| split(text.encode_utf16().collect());
        assert_eq!(
            line(r#""C:\Program Files\nodejs\node.exe" "a b" c"#).unwrap(),
            [r"C:\Program Files\nodejs\node.exe", "a b", "c"]
        );
        assert_eq!(line(""), None);
    }
}
