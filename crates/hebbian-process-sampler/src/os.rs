//! Probes of one live process, read by pid when asked: cwd, argv, start time,
//! CPU time, session id, descriptors and threads. [`listing`] lists them all.

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub(crate) mod listing;
pub(crate) mod naming;
pub(crate) mod programs;
#[cfg(windows)]
pub(crate) mod windows;
#[cfg(windows)]
pub use windows::{
    process_argv, process_cpu_time, process_resources, process_start_time, process_start_unix_ms,
};

use crate::ForegroundProcess;
#[cfg(target_os = "linux")]
use std::fs::{self, File};
#[cfg(any(target_os = "macos", target_os = "ios"))]
use std::io;
#[cfg(target_os = "linux")]
use std::io::Read;
use std::path::PathBuf;
#[cfg(not(windows))]
use std::time::Duration;

#[cfg(any(target_os = "macos", target_os = "linux"))]
const MAX_PROCESS_ARGUMENT_BYTES: usize = 1024 * 1024;

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) fn process_session_id(pid: u32) -> io::Result<Option<u32>> {
    let pid = libc::pid_t::try_from(pid)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "process id is out of range"))?;
    let session_id = unsafe { libc::getsid(pid) };
    classify_process_session_id(if session_id < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(session_id)
    })
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn classify_process_session_id(result: io::Result<libc::pid_t>) -> io::Result<Option<u32>> {
    match result {
        Ok(session_id) => u32::try_from(session_id)
            .map(Some)
            .map_err(|_| io::Error::other("process session id is out of range")),
        // A process seen by `ps` can naturally disappear before `getsid`.
        // It is no longer a live session member, so omitting that stale row
        // keeps the census exact rather than poisoning every fresh snapshot.
        Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "macos")]
#[must_use]
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    read_process_cwd(pid).ok().flatten()
}

/// `process_cwd`, with why the kernel gave none.
#[cfg(target_os = "macos")]
fn read_process_cwd(pid: u32) -> std::io::Result<Option<PathBuf>> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    let result = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size,
        )
    };
    if result != size {
        return Err(std::io::Error::last_os_error());
    }
    let bytes = unsafe {
        std::slice::from_raw_parts(
            info.pvi_cdir.vip_path.as_ptr().cast::<u8>(),
            libc::MAXPATHLEN as usize,
        )
    };
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(0);
    Ok((end > 0).then(|| PathBuf::from(OsStr::from_bytes(&bytes[..end]))))
}

#[cfg(target_os = "linux")]
#[must_use]
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
#[must_use]
pub fn process_cwd(_pid: u32) -> Option<PathBuf> {
    None
}

/// CPU time one live process has used, plus what its reaped descendants used.
#[cfg(target_os = "macos")]
#[must_use]
pub fn process_cpu_time(pid: u32) -> Option<Duration> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v1>::zeroed();
    // SAFETY: proc_pid_rusage receives a V1-sized writable buffer and the
    // record is read only after the kernel reports success.
    let result = unsafe {
        libc::proc_pid_rusage(
            libc::c_int::try_from(pid).ok()?,
            libc::RUSAGE_INFO_V1,
            usage.as_mut_ptr().cast::<libc::rusage_info_t>(),
        )
    };
    if result != 0 {
        return None;
    }
    // SAFETY: the successful call above initialized the complete V1 record.
    let usage = unsafe { usage.assume_init() };
    let ticks = [
        usage.ri_user_time,
        usage.ri_system_time,
        usage.ri_child_user_time,
        usage.ri_child_system_time,
    ]
    .into_iter()
    .fold(0_u128, |total, ticks| total + u128::from(ticks));
    let (numerator, denominator) = mach_timebase()?;
    // Rusage counters are Mach ticks; widen before scaling so a long-lived
    // process cannot overflow mid-conversion.
    let nanos = ticks * u128::from(numerator) / u128::from(denominator);
    Some(Duration::from_nanos(u64::try_from(nanos).ok()?))
}

// libc deprecates its Mach bindings in favour of a separate crate; this is the
// same system call, and its only use here.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn mach_timebase() -> Option<(u32, u32)> {
    static TIMEBASE: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    *TIMEBASE.get_or_init(|| {
        let mut timebase = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: mach_timebase_info writes one correctly sized record.
        let result = unsafe { libc::mach_timebase_info(&mut timebase) };
        (result == 0 && timebase.numer != 0 && timebase.denom != 0)
            .then_some((timebase.numer, timebase.denom))
    })
}

/// CPU time one live process has used, plus what its reaped descendants used.
#[cfg(target_os = "linux")]
#[must_use]
pub fn process_cpu_time(pid: u32) -> Option<Duration> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let ticks = linux_stat_cpu_ticks(&stat)?;
    // SAFETY: sysconf with _SC_CLK_TCK has no pointer arguments.
    let ticks_per_second = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()
        .filter(|ticks| *ticks > 0)?;
    let nanos = u128::from(ticks) * 1_000_000_000 / u128::from(ticks_per_second);
    Some(Duration::from_nanos(u64::try_from(nanos).ok()?))
}

/// `utime + stime + cutime + cstime` from one `/proc/<pid>/stat` line.
#[cfg(any(test, target_os = "linux"))]
fn linux_stat_cpu_ticks(stat: &str) -> Option<u64> {
    let fields = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .skip(11)
        .take(4)
        .map(|field| field.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    if fields.len() != 4 {
        return None;
    }
    fields
        .into_iter()
        .try_fold(0_u64, |total, ticks| total.checked_add(ticks))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
#[must_use]
pub fn process_cpu_time(_pid: u32) -> Option<Duration> {
    None
}

/// The strings of a `/proc` block, in which each ends with a NUL. A program
/// that wrote over its arguments may leave the last one unended.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn nul_ended(bytes: &[u8]) -> Vec<&[u8]> {
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if bytes.is_empty() {
        return Vec::new();
    }
    bytes.split(|byte| *byte == 0).collect()
}

#[cfg(any(target_os = "linux", test))]
fn nul_separated_arguments(bytes: &[u8]) -> Option<Vec<String>> {
    text_arguments(nul_ended(bytes))
}

/// `arguments` as text, without the empty ones; `None` when one is not text.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn text_arguments(arguments: Vec<&[u8]>) -> Option<Vec<String>> {
    arguments
        .into_iter()
        .filter(|argument| !argument.is_empty())
        .map(|argument| std::str::from_utf8(argument).ok().map(ToString::to_string))
        .collect()
}

/// The arguments of a `KERN_PROCARGS2` block, without the empty ones. They
/// are the counted ones, so no entry of the environment is taken for one.
#[cfg(any(target_os = "macos", test))]
fn macos_process_arguments(bytes: &[u8]) -> Option<Vec<String>> {
    text_arguments(procargs2(bytes)?.arguments)
}

/// A `KERN_PROCARGS2` block's arguments and environment, exactly. It holds the
/// argument count, the path the program was started by and its NUL padding,
/// then the arguments and the environment, each string ended by a NUL; an
/// empty string ends the environment. `None` when fewer arguments than
/// counted are whole.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn procargs2(bytes: &[u8]) -> Option<StartStrings<'_>> {
    let count = libc::c_int::from_ne_bytes(bytes.get(..4)?.try_into().ok()?);
    let count = usize::try_from(count).ok()?;
    let rest = bytes.get(4..)?;
    let mut rest = past_nuls(&rest[rest.iter().position(|byte| *byte == 0)?..]);
    let arguments = (0..count)
        .map(|_| take_nul_ended(&mut rest))
        .collect::<Option<Vec<_>>>()?;
    // A program that wrote its title over its arguments, as Node does, left
    // NULs where the rest of them were.
    let mut rest = past_nuls(rest);
    let mut environment = Vec::new();
    while let Some(entry) = take_nul_ended(&mut rest).filter(|entry| !entry.is_empty()) {
        environment.push(entry);
    }
    Some(StartStrings {
        arguments,
        environment,
    })
}

/// What a program was started with: its arguments, then its environment.
/// Not `Debug`: the environment holds this user's secrets.
#[cfg(any(target_os = "macos", test))]
pub(crate) struct StartStrings<'a> {
    pub(crate) arguments: Vec<&'a [u8]>,
    pub(crate) environment: Vec<&'a [u8]>,
}

#[cfg(any(target_os = "macos", test))]
fn past_nuls(bytes: &[u8]) -> &[u8] {
    &bytes[bytes
        .iter()
        .position(|byte| *byte != 0)
        .unwrap_or(bytes.len())..]
}

/// The string `rest` starts with, up to its NUL, which `rest` is moved past.
#[cfg(any(target_os = "macos", test))]
fn take_nul_ended<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let bytes = *rest;
    let end = bytes.iter().position(|byte| *byte == 0)?;
    *rest = &bytes[end + 1..];
    Some(&bytes[..end])
}

/// The file a process runs, where it is now; `None` when it was deleted.
/// The arguments still hold the path it was started by.
#[cfg(target_os = "macos")]
pub(crate) fn program_path(pid: u32) -> io::Result<Option<Vec<u8>>> {
    let mut path = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the call writes at most `path.len()` bytes into `path`.
    let length = unsafe {
        libc::proc_pidpath(
            pid as libc::c_int,
            path.as_mut_ptr().cast::<std::ffi::c_void>(),
            path.len() as u32,
        )
    };
    if length <= 0 {
        let error = io::Error::last_os_error();
        return match error.raw_os_error() {
            Some(libc::ENOENT) => Ok(None),
            _ => Err(error),
        };
    }
    path.truncate(length as usize);
    Ok(Some(path))
}

/// Returns the exact OS argument vector for one live process. Callers use this
/// only as corroborating runtime evidence; unavailable or non-UTF-8 arguments
/// fail closed.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[must_use]
pub fn process_argv(pid: u32) -> Option<Vec<String>> {
    arguments_from_bytes(&process_argument_bytes(pid)?)
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn arguments_from_bytes(bytes: &[u8]) -> Option<Vec<String>> {
    #[cfg(target_os = "macos")]
    return macos_process_arguments(bytes);
    #[cfg(target_os = "linux")]
    {
        if bytes.is_empty() {
            return None;
        }
        nul_separated_arguments(bytes)
    }
}

/// One live process's `KERN_PROCARGS2` bytes, at most
/// `MAX_PROCESS_ARGUMENT_BYTES`: its argument count, executable path,
/// arguments and environment. Only the person's own processes can be read.
#[cfg(target_os = "macos")]
pub(crate) fn process_argument_bytes(pid: u32) -> Option<Vec<u8>> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size = 0;
    let size_result = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if size_result != 0 || size == 0 || size > MAX_PROCESS_ARGUMENT_BYTES {
        return None;
    }
    let mut bytes = vec![0_u8; size];
    let read_result = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            bytes.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if read_result != 0 || size == 0 || size > bytes.len() {
        return None;
    }
    bytes.truncate(size);
    Some(bytes)
}

/// One process's `/proc/<pid>/cmdline`, at most `MAX_PROCESS_ARGUMENT_BYTES`:
/// its arguments, each ended by a NUL. Empty for a kernel thread or a zombie.
#[cfg(target_os = "linux")]
pub(crate) fn process_argument_bytes(pid: u32) -> Option<Vec<u8>> {
    process_file(pid, "cmdline")
}

/// One of `/proc/<pid>`'s files, as `cmdline` or `environ`, at most
/// `MAX_PROCESS_ARGUMENT_BYTES`; `None` when it is larger or can't be read.
#[cfg(target_os = "linux")]
pub(crate) fn process_file(pid: u32, file: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(format!("/proc/{pid}/{file}"))
        .ok()?
        .take(MAX_PROCESS_ARGUMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_PROCESS_ARGUMENT_BYTES).then_some(bytes)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
#[must_use]
pub fn process_argv(_pid: u32) -> Option<Vec<String>> {
    None
}

/// Read the exact argument vector for the sampled foreground process only
/// while its PID still names the same OS process instance.
#[must_use]
pub fn foreground_process_argv(process: ForegroundProcess) -> Option<Vec<String>> {
    if process_start_time(process.pid) != Some(process.start_time) {
        return None;
    }
    let arguments = process_argv(process.pid)?;
    (process_start_time(process.pid) == Some(process.start_time)).then_some(arguments)
}

#[cfg(target_os = "linux")]
#[must_use]
pub fn process_start_time(pid: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_name = stat.rsplit_once(')')?.1.trim_start();
    after_name
        .split_whitespace()
        .nth(19)?
        .parse::<u64>()
        .ok()
        .filter(|value| *value != 0)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[must_use]
pub fn process_start_time(pid: u32) -> Option<u64> {
    process_state(pid)?.start_time
}

/// How the kernel shows one process: when it started, in
/// [`process_start_time`]'s unit, and whether it is stopped or a zombie.
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessState {
    pub start_time: Option<u64>,
    pub stopped: bool,
    pub zombie: bool,
    /// Whether this user may read the rest of it: its open files, arguments
    /// and working directory. Not for a process that runs as another user,
    /// such as a setuid program the person started.
    pub inspectable: bool,
}

/// One process's [`ProcessState`], `None` when it can't be read.
///
/// `proc_pidinfo` answers only for a process whose effective user is the
/// caller's. A setuid program the person starts, such as `ps`, `top` or
/// `sudo`, runs as root in their own session, and a stop that froze one could
/// never prove that session and end it (hebbianai/dure#2396). For such a
/// process the process table answers instead, as it does for `ps`.
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[must_use]
pub fn process_state(pid: u32) -> Option<ProcessState> {
    let asked = libc::c_int::try_from(pid).ok()?;
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a writable proc_bsdinfo of `size` bytes, which
    // proc_pidinfo fills for the requested process when it returns `size`.
    let result = unsafe {
        libc::proc_pidinfo(
            asked,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    if result == size {
        return Some(ProcessState {
            start_time: info
                .pbi_start_tvsec
                .checked_mul(1_000_000)
                .and_then(|seconds| seconds.checked_add(info.pbi_start_tvusec))
                .filter(|value| *value != 0),
            stopped: info.pbi_status == libc::SSTOP,
            zombie: info.pbi_status == libc::SZOMB,
            inspectable: true,
        });
    }
    #[cfg(target_os = "macos")]
    if io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) {
        return listing::table_state(pid).ok().flatten();
    }
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios", windows)))]
#[must_use]
pub fn process_start_time(_pid: u32) -> Option<u64> {
    None
}

/// A [`process_start_time`] on the wall clock, in Unix milliseconds: what a
/// provider's own records are stamped with.
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[must_use]
pub fn process_start_unix_ms(process_start_time: u64) -> Option<u64> {
    process_start_time.checked_div(1_000)
}

#[cfg(target_os = "linux")]
#[must_use]
pub fn process_start_unix_ms(process_start_time: u64) -> Option<u64> {
    let boot_seconds = fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .parse::<u64>()
        .ok()?;
    // SAFETY: sysconf reads a process-global constant and has no pointer args.
    let ticks_per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let ticks_per_second = u64::try_from(ticks_per_second)
        .ok()
        .filter(|value| *value > 0)?;
    boot_seconds.checked_mul(1_000)?.checked_add(
        process_start_time
            .checked_mul(1_000)?
            .checked_div(ticks_per_second)?,
    )
}

#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "linux", windows)))]
#[must_use]
pub fn process_start_unix_ms(_process_start_time: u64) -> Option<u64> {
    None
}

/// How many descriptors and threads one process holds. Either count is `None`
/// when the OS does not report it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ProcessResources {
    pub open_descriptors: Option<u32>,
    pub threads: Option<u32>,
}

/// Reads both counts with `proc_pidinfo`, which needs no descriptor of its own,
/// so it still answers for a process that has run out of them.
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[must_use]
pub fn process_resources(pid: u32) -> ProcessResources {
    ProcessResources {
        open_descriptors: macos_open_descriptors(pid),
        threads: macos_threads(pid),
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn macos_open_descriptors(pid: u32) -> Option<u32> {
    const ENTRY: usize = std::mem::size_of::<libc::proc_fdinfo>();
    // Without a buffer the call reports the size of the descriptor table, which
    // bounds the open descriptors. Leave room for descriptors opened meanwhile.
    let table = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDLISTFDS,
            0,
            std::ptr::null_mut(),
            0,
        )
    };
    let capacity = usize::try_from(table).ok().filter(|bytes| *bytes > 0)? / ENTRY + 16;
    let mut entries = vec![
        libc::proc_fdinfo {
            proc_fd: 0,
            proc_fdtype: 0,
        };
        capacity
    ];
    let filled = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDLISTFDS,
            0,
            entries.as_mut_ptr().cast(),
            libc::c_int::try_from(capacity * ENTRY).ok()?,
        )
    };
    u32::try_from(usize::try_from(filled).ok().filter(|bytes| *bytes > 0)? / ENTRY).ok()
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn macos_threads(pid: u32) -> Option<u32> {
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
    let result = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTASKINFO,
            0,
            (&mut info as *mut libc::proc_taskinfo).cast(),
            size,
        )
    };
    (result == size)
        .then(|| u32::try_from(info.pti_threadnum).ok())
        .flatten()
}

/// Reads both counts from `/proc`. Reading needs a descriptor, so a process
/// that has run out of them gets `None` for itself.
#[cfg(target_os = "linux")]
#[must_use]
pub fn process_resources(pid: u32) -> ProcessResources {
    let open_descriptors = fs::read_dir(format!("/proc/{pid}/fd"))
        .ok()
        .and_then(|entries| u32::try_from(entries.count()).ok())
        // The listing includes the descriptor that reads it.
        .map(|count| {
            if pid == std::process::id() {
                count.saturating_sub(1)
            } else {
                count
            }
        });
    let threads = fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|status| {
            status
                .lines()
                .find_map(|line| line.strip_prefix("Threads:"))
                .and_then(|value| value.trim().parse().ok())
        });
    ProcessResources {
        open_descriptors,
        threads,
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "ios", windows)))]
#[must_use]
pub fn process_resources(_pid: u32) -> ProcessResources {
    ProcessResources::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    use std::fs::{self, File};
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    use std::thread;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    use std::time::Instant;

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn darwin_process_session_lookup_distinguishes_disappearance_from_observation_failure() {
        assert_eq!(
            classify_process_session_id(Err(io::Error::from_raw_os_error(libc::ESRCH))).unwrap(),
            None
        );
        let error = classify_process_session_id(Err(io::Error::from_raw_os_error(libc::EPERM)))
            .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(libc::EPERM));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_process_running_as_another_user_still_has_its_start_time() {
        // launchd runs as root. proc_pidinfo refuses its details to a person
        // as it refuses a setuid program they started (hebbianai/dure#2396).
        let launchd = listing::list(usize::MAX)
            .unwrap()
            .0
            .into_iter()
            .find(|process| process.pid == 1)
            .expect("launchd is listed");
        assert!(launchd.start_time.is_some());
        assert_eq!(
            process_state(1),
            Some(ProcessState {
                start_time: launchd.start_time,
                stopped: false,
                zombie: false,
                inspectable: false,
            })
        );
        assert_eq!(process_start_time(1), launchd.start_time);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_process_table_shows_a_process_as_proc_pidinfo_does() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        let process = libc::pid_t::try_from(pid).unwrap();
        let wait_for = |condition: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !condition() {
                assert!(Instant::now() < deadline, "process {pid} did not change");
                thread::sleep(Duration::from_millis(10));
            }
        };

        let running = process_state(pid).expect("a child of ours is read");
        assert!(running.start_time.is_some() && !running.stopped && !running.zombie);
        assert!(running.inspectable);
        let table = |pid| {
            listing::table_state(pid)
                .unwrap()
                .map(|state| ProcessState {
                    inspectable: true,
                    ..state
                })
        };
        assert_eq!(table(pid), Some(running));

        // SAFETY: the child is unreaped, so its pid names it.
        assert_eq!(unsafe { libc::kill(process, libc::SIGSTOP) }, 0);
        wait_for(&|| process_state(pid).is_some_and(|state| state.stopped));
        assert_eq!(table(pid), process_state(pid));

        // SAFETY: as above.
        assert_eq!(unsafe { libc::kill(process, libc::SIGKILL) }, 0);
        wait_for(&|| {
            listing::list(usize::MAX)
                .unwrap()
                .0
                .iter()
                .any(|listed| listed.pid == pid && listed.zombie)
        });
        assert_eq!(listing::table_state(pid).unwrap(), None);
        child.wait().unwrap();
    }

    #[test]
    fn linux_stat_cpu_ticks_add_own_and_reaped_child_time() {
        // The command name may contain spaces and parentheses; fields are
        // counted after its closing parenthesis.
        let stat = "4242 (node (worker) x) S 1 4242 4242 0 -1 4194560 100 0 0 0 \
                    250 50 1000 200 20 0 9 0 123456 1000000 100";
        assert_eq!(linux_stat_cpu_ticks(stat), Some(1_500));
        assert_eq!(linux_stat_cpu_ticks("4242 (sh) S 1 2 3"), None);
        assert_eq!(
            linux_stat_cpu_ticks("4242 (sh) S 1 2 3 0 -1 0 0 0 0 0 1 x 0 0 20"),
            None
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn current_process_cpu_time_grows_with_work() {
        let pid = std::process::id();
        let before = process_cpu_time(pid).unwrap();
        let started = Instant::now();
        let mut spin = 0_u64;
        while started.elapsed() < Duration::from_millis(200) {
            spin = std::hint::black_box(spin.wrapping_add(1));
        }
        assert!(process_cpu_time(pid).unwrap() > before);
        assert_eq!(process_cpu_time(0), None);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn process_cpu_time_agrees_with_the_kernel_rusage_of_this_process() {
        fn rusage_time(who: libc::c_int) -> Duration {
            let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
            // SAFETY: getrusage writes one rusage record for a valid `who`.
            assert_eq!(unsafe { libc::getrusage(who, usage.as_mut_ptr()) }, 0);
            // SAFETY: the successful call above initialized the record.
            let usage = unsafe { usage.assume_init() };
            [usage.ru_utime, usage.ru_stime]
                .into_iter()
                .map(|time| {
                    Duration::from_secs(time.tv_sec as u64)
                        + Duration::from_micros(time.tv_usec as u64)
                })
                .sum()
        }
        // An independent, microsecond-unit source read between two of ours.
        // Native counters in the wrong unit (Mach ticks on Apple silicon are
        // about 42 ns) would be off by an order of magnitude, which shows once
        // the process has used well over the tolerance.
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut spin = 0_u64;
        while rusage_time(libc::RUSAGE_SELF) < Duration::from_millis(300)
            && Instant::now() < deadline
        {
            spin = std::hint::black_box(spin.wrapping_add(1));
        }
        let pid = std::process::id();
        let before = process_cpu_time(pid).unwrap();
        let kernel = rusage_time(libc::RUSAGE_SELF) + rusage_time(libc::RUSAGE_CHILDREN);
        let after = process_cpu_time(pid).unwrap();
        let tolerance = Duration::from_millis(50);
        assert!(before <= kernel + tolerance, "{before:?} > {kernel:?}");
        assert!(kernel <= after + tolerance, "{kernel:?} > {after:?}");
    }

    #[test]
    fn current_process_has_a_stable_nonzero_start_time() {
        let pid = std::process::id();
        let first = process_start_time(pid).unwrap();
        assert_ne!(first, 0);
        assert_eq!(process_start_time(pid), Some(first));
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn current_process_resources_count_held_descriptors_and_threads() {
        let files: Vec<File> = (0..64).map(|_| File::open("/dev/null").unwrap()).collect();
        let (release, parked) = std::sync::mpsc::channel::<()>();
        let worker = thread::spawn(move || parked.recv());

        let resources = process_resources(std::process::id());
        assert!(resources.open_descriptors.unwrap() >= 64, "{resources:?}");
        assert!(resources.threads.unwrap() >= 2, "{resources:?}");
        drop(release);
        worker.join().unwrap().unwrap_err();
        drop(files);
    }

    #[test]
    fn resources_of_an_exited_process_are_unknown() {
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert_eq!(process_resources(pid), ProcessResources::default());
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn current_process_cwd_matches_the_os_projection() {
        let expected = fs::canonicalize(std::env::current_dir().unwrap()).unwrap();
        let observed = fs::canonicalize(process_cwd(std::process::id()).unwrap()).unwrap();
        assert_eq!(observed, expected);
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn current_process_arguments_match_the_test_binary() {
        let arguments = process_argv(std::process::id()).unwrap();
        assert!(!arguments.is_empty());
        assert!(arguments[0].contains("hebbian_process_sampler"));
    }

    #[test]
    fn nul_separated_arguments_reject_non_utf8_input() {
        assert_eq!(
            nul_separated_arguments(b"codex\0resume\0thread\0"),
            Some(vec!["codex".into(), "resume".into(), "thread".into()])
        );
        assert_eq!(nul_separated_arguments(b"codex\0\xff\0"), None);
    }

    #[test]
    fn a_procargs2_block_gives_its_arguments_and_environment_exactly() {
        let mut bytes = (3_i32).to_ne_bytes().to_vec();
        bytes.extend_from_slice(
            b"/bin/claude\0\0\0claude\0\0--resume\0CLAUDE_CONFIG_DIR=/a\0HOME=/h\0\0LATER=1\0",
        );
        let strings = procargs2(&bytes).unwrap();
        assert_eq!(strings.arguments, [&b"claude"[..], b"", b"--resume"]);
        // An empty string ends the environment, as does the block's end.
        assert_eq!(
            strings.environment,
            [&b"CLAUDE_CONFIG_DIR=/a"[..], b"HOME=/h"]
        );
        let mut unended = (1_i32).to_ne_bytes().to_vec();
        unended.extend_from_slice(b"/bin/claude\0claude\0HOME=/h\0");
        assert_eq!(procargs2(&unended).unwrap().environment, [&b"HOME=/h"[..]]);
        let mut titled = (2_i32).to_ne_bytes().to_vec();
        titled.extend_from_slice(b"/bin/node\0\0claude\0\0\0\0\0\0\0\0CLAUDE_CONFIG_DIR=/a\0");
        let strings = procargs2(&titled).unwrap();
        assert_eq!(strings.arguments, [&b"claude"[..], b""]);
        assert_eq!(strings.environment, [&b"CLAUDE_CONFIG_DIR=/a"[..]]);
        // Fewer arguments than counted are not read.
        let mut cut = (3_i32).to_ne_bytes().to_vec();
        cut.extend_from_slice(b"/bin/claude\0\0claude\0--resume");
        assert!(procargs2(&cut).is_none());
    }

    #[test]
    fn macos_arguments_stop_at_argc_before_the_environment() {
        let mut bytes = (3_i32).to_ne_bytes().to_vec();
        bytes.extend_from_slice(b"/bin/codex\0\0codex\0resume\0thread\0SPOOFED=resume\0");
        assert_eq!(
            macos_process_arguments(&bytes),
            Some(vec!["codex".into(), "resume".into(), "thread".into()])
        );
        // An empty argument is one of them, not room for the environment.
        let mut bytes = (3_i32).to_ne_bytes().to_vec();
        bytes.extend_from_slice(b"/bin/codex\0\0codex\0\0thread\0SPOOFED=resume\0");
        assert_eq!(
            macos_process_arguments(&bytes),
            Some(vec!["codex".into(), "thread".into()])
        );
    }

    #[test]
    fn a_proc_block_is_read_string_by_string() {
        assert_eq!(
            nul_ended(b"claude\0\0--resume\0"),
            [&b"claude"[..], b"", b"--resume"]
        );
        assert_eq!(nul_ended(b"A=1\0B=2\0"), [&b"A=1"[..], b"B=2"]);
        // A program that wrote over its arguments may leave no last NUL.
        assert_eq!(nul_ended(b"claude"), [&b"claude"[..]]);
        assert!(nul_ended(b"").is_empty());
    }
}
