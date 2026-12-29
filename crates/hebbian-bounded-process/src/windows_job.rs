//! Kernel-owned Windows process containment shared by probes and launchers.

use std::ffi::{OsStr, c_void};
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr::null;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, GetLastError, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation, OpenJobObjectW,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::SystemServices::{JOB_OBJECT_QUERY, JOB_OBJECT_TERMINATE};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, GetProcessId, OpenThread, ResumeThread,
    THREAD_SUSPEND_RESUME,
};

/// The last handle kills the entire Job, including background descendants.
/// Nothing may leave it, except after [`WindowsJob::let_leave_on_request`] or
/// from [`WindowsJob::of_one`]. Assign a child before releasing its
/// suspended thread or cooperative launch barrier.
pub struct WindowsJob(OwnedHandle);

/// The creation flags of a program that waits for
/// [`WindowsJob::assign_waiting`]. It gets no console window either, as with
/// [`crate::without_console_window`].
pub const STARTS_WAITING: u32 = CREATE_SUSPENDED | CREATE_NO_WINDOW;

/// `std` keeps the handle of a new program's thread to itself, so this looks
/// for it.
fn run_waiting(process: BorrowedHandle<'_>) -> io::Result<()> {
    let id = unsafe { GetProcessId(process.as_raw_handle()) };
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let threads = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..THREADENTRY32::default()
    };
    let mut resumed = false;
    let mut more = unsafe { Thread32First(threads.as_raw_handle(), &raw mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == id {
            let raw = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID) };
            if raw.is_null() {
                return Err(io::Error::last_os_error());
            }
            let thread = unsafe { OwnedHandle::from_raw_handle(raw) };
            if unsafe { ResumeThread(thread.as_raw_handle()) } == u32::MAX {
                return Err(io::Error::last_os_error());
            }
            resumed = true;
        }
        more = unsafe { Thread32Next(threads.as_raw_handle(), &raw mut entry) } != 0;
    }
    if resumed {
        Ok(())
    } else {
        Err(io::Error::from(io::ErrorKind::NotFound))
    }
}

impl WindowsJob {
    pub fn create(name: Option<&OsStr>) -> io::Result<Self> {
        let name = name.map(wide_name).transpose()?;
        let raw = unsafe { CreateJobObjectW(null(), name.as_ref().map_or(null(), |v| v.as_ptr())) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let already_exists = name.is_some() && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let job = Self(unsafe { OwnedHandle::from_raw_handle(raw) });
        if already_exists {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Job already exists",
            ));
        }
        job.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE)?;
        Ok(job)
    }

    /// A Job that ends `process` with this one, as if both were one process.
    /// What `process` starts from now on stays outside this Job.
    pub fn of_one(process: BorrowedHandle<'_>) -> io::Result<Self> {
        let job = Self::create(None)?;
        job.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK)?;
        job.assign(process)?;
        Ok(job)
    }

    /// Lets a program leave the Job that is started to do so. Dure's backend is
    /// when an agent's command starts it, since other agents need it longer.
    pub fn let_leave_on_request(&self) -> io::Result<()> {
        self.limit(JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK)
    }

    /// Lets what is still in the Job run on once its last handle closes.
    pub fn release(&self) -> io::Result<()> {
        self.limit(0)
    }

    fn limit(&self, flags: u32) -> io::Result<()> {
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = flags;
        let configured = unsafe {
            SetInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast::<c_void>(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Opens the existing kernel object; absence never creates a replacement.
    pub fn open(name: &OsStr) -> io::Result<Option<Self>> {
        let name = wide_name(name)?;
        let raw =
            unsafe { OpenJobObjectW(JOB_OBJECT_QUERY | JOB_OBJECT_TERMINATE, 0, name.as_ptr()) };
        if raw.is_null() {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) {
                Ok(None)
            } else {
                Err(error)
            };
        }
        Ok(Some(Self(unsafe { OwnedHandle::from_raw_handle(raw) })))
    }

    pub fn assign(&self, process: BorrowedHandle<'_>) -> io::Result<()> {
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), process.as_raw_handle()) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Puts `process` in this Job and lets it run. Its command was started with
    /// [`STARTS_WAITING`], so nothing it starts can be outside the Job.
    pub fn assign_waiting(&self, process: BorrowedHandle<'_>) -> io::Result<()> {
        self.assign(process)?;
        run_waiting(process)
    }

    /// Whether `process` runs in this Job, also by way of a Job inside it.
    pub fn holds(&self, process: BorrowedHandle<'_>) -> io::Result<bool> {
        let mut inside = 0;
        if unsafe {
            IsProcessInJob(
                process.as_raw_handle(),
                self.0.as_raw_handle(),
                &raw mut inside,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(inside != 0)
    }

    pub fn terminate(&self, exit_code: u32) -> io::Result<()> {
        if unsafe { TerminateJobObject(self.0.as_raw_handle(), exit_code) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn is_empty(&self) -> io::Result<bool> {
        let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        if unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectBasicAccountingInformation,
                (&raw mut accounting).cast::<c_void>(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(accounting.ActiveProcesses == 0)
    }

    pub fn wait_empty(&self, timeout: Duration) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        while !self.is_empty()? {
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Job retirement timed out",
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
}

fn wide_name(name: &OsStr) -> io::Result<Vec<u16>> {
    let mut name = name.encode_wide().collect::<Vec<_>>();
    if name.is_empty() || name.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Job name",
        ));
    }
    name.push(0);
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead as _, BufReader, Read as _, Write as _};
    use std::os::windows::io::AsHandle as _;
    use std::os::windows::process::CommandExt as _;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::System::Threading::CREATE_BREAKAWAY_FROM_JOB;

    /// How the program that is in the Job starts another one.
    const FLAGS: &str = "WINDOWS_JOB_TEST_FLAGS";

    /// The program in the Job. It waits for a line first, so that nothing is
    /// started before the Job is there.
    #[test]
    fn starts_another() {
        let Ok(flags) = std::env::var(FLAGS) else {
            return;
        };
        std::io::stdin().read_line(&mut String::new()).unwrap();
        Command::new("ping.exe")
            .args(["-n", "5", "127.0.0.1"])
            .stdin(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | flags.parse::<u32>().unwrap())
            .spawn()
            .unwrap()
            .wait()
            .unwrap();
    }

    type NewJob = fn(BorrowedHandle<'_>) -> WindowsJob;

    /// Whether what a program in the Jobs starts lives on once they are gone.
    fn outlives(jobs: &[NewJob], flags: u32) -> bool {
        let mut program = Command::new(std::env::current_exe().unwrap());
        program.args([
            "--exact",
            "windows_job::tests::starts_another",
            "--nocapture",
        ]);
        let mut program = crate::without_console_window(&mut program)
            .env(FLAGS, flags.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let jobs = jobs.iter().map(|job| job(program.as_handle()));
        let jobs: Vec<_> = jobs.collect();
        program.stdin.take().unwrap().write_all(b"\n").unwrap();
        let mut output = BufReader::new(program.stdout.take().unwrap());
        let mut line = String::new();
        while !line.contains("127.0.0.1") {
            line.clear();
            assert_ne!(output.read_line(&mut line).unwrap(), 0, "ping didn't start");
        }
        drop(jobs);
        program.wait().unwrap();
        let mut rest = Vec::new();
        output.read_to_end(&mut rest).unwrap();
        String::from_utf8_lossy(&rest).matches("127.0.0.1").count() >= 4
    }

    fn plain(process: BorrowedHandle<'_>) -> WindowsJob {
        let job = WindowsJob::create(None).unwrap();
        job.assign(process).unwrap();
        job
    }

    fn of_an_agent(process: BorrowedHandle<'_>) -> WindowsJob {
        let job = plain(process);
        job.let_leave_on_request().unwrap();
        job
    }

    fn of_one(process: BorrowedHandle<'_>) -> WindowsJob {
        WindowsJob::of_one(process).unwrap()
    }

    #[test]
    fn a_program_that_waits_does_nothing_before_it_is_in_the_job() {
        let mut program = Command::new("cmd.exe")
            .args(["/d", "/c", "exit 7"])
            .creation_flags(STARTS_WAITING)
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(program.try_wait().unwrap().is_none(), "it ran at once");
        let job = WindowsJob::create(None).unwrap();

        job.assign_waiting(program.as_handle()).unwrap();

        assert!(job.holds(program.as_handle()).unwrap());
        assert_eq!(program.wait().unwrap().code(), Some(7));
    }

    #[test]
    fn a_job_ends_what_was_started_in_it_and_lets_go_only_what_it_says() {
        let asked = CREATE_BREAKAWAY_FROM_JOB;
        let cases: [(&[NewJob], u32, bool); 6] = [
            (&[plain], 0, false),
            (&[of_an_agent], 0, false),
            (&[of_an_agent], asked, true),
            (&[of_one], 0, true),
            (&[of_an_agent, of_one], 0, false),
            (&[of_an_agent, of_one], asked, true),
        ];
        std::thread::scope(|scope| {
            for (number, (jobs, flags, lives_on)) in cases.into_iter().enumerate() {
                scope.spawn(move || {
                    assert_eq!(outlives(jobs, flags), lives_on, "case {number}");
                });
            }
        });
    }
}
