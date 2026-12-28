//! The connection process of a non-PTY OpenSSH command. Follow only the
//! direct parent or the shell running this command. An interactive shell,
//! a listener and a privilege monitor are never candidates.
use hmux_client::{HeldLocalProcess, local_process_ids};
use std::io;

pub(super) use platform::now;

pub(super) struct Connection {
    held: HeldLocalProcess,
    identity: Identity,
}

#[derive(Debug, Eq, PartialEq)]
struct Identity {
    pid: u32,
    started: u64,
    connection_pid: u32,
    connection_started: u64,
}

impl Connection {
    pub(super) fn own() -> Option<Self> {
        let identity = ancestor()?;
        let held = HeldLocalProcess::hold(identity.pid).ok()?;
        let connection = Self { held, identity };
        connection.verified().then_some(connection)
    }

    pub(super) fn connection_started(&self) -> u64 {
        self.identity.connection_started
    }

    /// Only for a different boot, including a removal on another server
    /// sharing this account's home. Compare the same process on both clocks.
    pub(super) fn connection_started_unix_ms(&self) -> Option<u64> {
        let process =
            hmux_client::exact_local_process_generation(self.identity.connection_pid).ok()?;
        let started = hmux_client::exact_process_start_unix_ms(&process).ok()?;
        self.verified().then_some(started)
    }

    fn verified(&self) -> bool {
        // SAFETY: geteuid takes no arguments.
        let uid = unsafe { libc::geteuid() };
        self.held
            .owner()
            .is_ok_and(|owner| owner.real_user == uid && owner.effective_user == uid)
            && ancestor().as_ref() == Some(&self.identity)
            && self.held.is_current().unwrap_or(false)
    }

    pub(super) fn end(&self) -> bool {
        self.verified() && self.held.signal(libc::SIGTERM).unwrap_or(false)
    }
}

struct Process {
    parent: u32,
    program: String,
    started: u64,
    args: Vec<String>,
}

fn connection_title(program: &str, title: &str) -> bool {
    matches!(program, "sshd" | "sshd-session")
        && title
            .strip_prefix(program)
            .and_then(|s| s.strip_prefix(": "))
            .and_then(|s| s.trim_end().strip_suffix("@notty"))
            .is_some_and(|user| !user.is_empty() && !user.contains([' ', '/', '[', ']']))
}

/// Only downgrade a receipt. A gateway started before an upgrade might not
/// participate in the lock protocol. Never signal anything found this way.
pub(super) fn other_gateway_binary() -> io::Result<bool> {
    let this = HeldLocalProcess::hold(std::process::id())?.executable()?;
    // SAFETY: geteuid takes no arguments.
    let uid = unsafe { libc::geteuid() };
    let gateway_start = |pid| {
        platform::process(pid, Some(uid))
            .filter(gateway_without_login)
            .map(|process| process.started)
    };
    for pid in local_process_ids()? {
        let Ok(pid) = u32::try_from(pid) else {
            continue;
        };
        if runs_another_binary(
            this,
            || gateway_start(pid),
            || HeldLocalProcess::hold(pid)?.executable(),
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn gateway_without_login(process: &Process) -> bool {
    process
        .args
        .get(1)
        .is_some_and(|arg| arg == "mobile-gateway")
        && !process
            .args
            .iter()
            .any(|arg| arg == "--login" || arg.starts_with("--login="))
}

/// Gateways end at any moment, also between two reads of one. Its program
/// can't be read then, or is that of the next process with its PID. A gateway
/// that has ended holds no connection, so only one still there counts.
fn runs_another_binary<T: PartialEq>(
    this: T,
    gateway_start: impl Fn() -> Option<u64>,
    executable: impl FnOnce() -> io::Result<T>,
) -> io::Result<bool> {
    let Some(started) = gateway_start() else {
        return Ok(false);
    };
    match executable() {
        Ok(program) if program == this => Ok(false),
        _ if gateway_start() != Some(started) => Ok(false),
        Ok(_) => Ok(true),
        Err(error) => Err(error),
    }
}

fn ancestor() -> Option<Identity> {
    // SAFETY: getppid takes no arguments.
    let mut pid = u32::try_from(unsafe { libc::getppid() }).ok()?;
    let mut process = platform::process(pid, None)?;
    if process.args.get(1).is_some_and(|arg| arg == "-c")
        && process
            .args
            .get(2)
            .is_some_and(|arg| arg.contains("mobile-gateway"))
    {
        pid = process.parent;
        process = platform::process(pid, None)?;
    }
    if !connection_title(&process.program, process.args.first()?) {
        return None;
    }
    let parent = platform::process(process.parent, None);
    let (connection_pid, connection_started) = connection_start(pid, &process, parent.as_ref());
    Some(Identity {
        pid,
        started: process.started,
        connection_pid,
        connection_started,
    })
}

// A visible privilege monitor dates the connection from before authentication.
// Remote Login can hide the root monitor. Use the serving child in that case,
// just as for a login forked directly by the listener.
fn connection_start(pid: u32, process: &Process, parent: Option<&Process>) -> (u32, u64) {
    if let Some(parent) = parent
        && parent.program == process.program
        && parent.started <= process.started
        && let Some(name) = process
            .args
            .first()
            .and_then(|arg| arg.trim_end().strip_suffix("@notty"))
        && parent
            .args
            .first()
            .is_some_and(|title| title.trim_end() == format!("{name} [priv]"))
    {
        return (process.parent, parent.started);
    }
    (pid, process.started)
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::fs;

    // /proc starttime is CLOCK_BOOTTIME in USER_HZ, including suspend.
    pub(crate) fn now() -> io::Result<u64> {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: clock_gettime receives one writable timespec. sysconf
        // takes only the numeric selector.
        let rate = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        if rate <= 0 || unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut ts) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(ts.tv_sec as u64 * rate as u64 + ts.tv_nsec as u64 * rate as u64 / 1_000_000_000)
    }

    fn stat(pid: u32) -> Option<(String, u32, u64)> {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let (_, rest) = stat.split_once('(')?;
        let (program, fields) = rest.rsplit_once(')')?;
        let fields: Vec<_> = fields.split_whitespace().collect();
        Some((
            program.into(),
            fields.get(1)?.parse().ok()?,
            fields.get(19)?.parse().ok()?,
        ))
    }

    pub(super) fn process(pid: u32, gateway_user: Option<u32>) -> Option<Process> {
        let (program, parent, started) = stat(pid)?;
        if let Some(uid) = gateway_user {
            use std::os::unix::fs::MetadataExt;
            if !program.starts_with("hmux")
                || fs::metadata(format!("/proc/{pid}")).ok()?.uid() != uid
            {
                return None;
            }
        }
        let args = fs::read_to_string(format!("/proc/{pid}/cmdline"))
            .ok()?
            .split('\0')
            .take(32)
            .map(str::to_owned)
            .collect();
        Some(Process {
            parent,
            program,
            started,
            args,
        })
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::mem::{MaybeUninit, size_of};

    pub(crate) fn now() -> io::Result<u64> {
        // SAFETY: reads the same absolute clock as ri_proc_start_abstime.
        unsafe extern "C" {
            fn mach_absolute_time() -> u64;
        }
        Ok(unsafe { mach_absolute_time() })
    }

    fn started(pid: i32) -> Option<u64> {
        let mut usage = MaybeUninit::<libc::rusage_info_v1>::zeroed();
        // SAFETY: the selected version matches the buffer. Read only on success.
        unsafe {
            if libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V1, usage.as_mut_ptr().cast()) != 0 {
                return None;
            }
            Some(usage.assume_init().ri_proc_start_abstime)
        }
    }

    pub(super) fn process(pid: u32, gateway_user: Option<u32>) -> Option<Process> {
        let pid = i32::try_from(pid).ok()?;
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: the flavor and size describe the output buffer exactly.
        let info = unsafe {
            if libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            ) != size
            {
                return None;
            }
            info.assume_init()
        };
        let program: String = info
            .pbi_comm
            .iter()
            .take_while(|c| **c != 0)
            .map(|c| *c as u8 as char)
            .collect();
        if gateway_user.is_some_and(|uid| info.pbi_uid != uid || !program.starts_with("hmux")) {
            return None;
        }
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut bytes = vec![0u8; 1024 * 1024];
        let mut len = bytes.len();
        // SAFETY: sysctl reads three selectors and writes up to len bytes.
        if unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                bytes.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        } != 0
        {
            return None;
        }
        // The argument count and executable path precede NUL padding and argv.
        let argc = i32::from_ne_bytes(bytes.get(..4)?.try_into().ok()?);
        let bytes = bytes.get(size_of::<i32>()..len)?;
        let first = bytes.iter().position(|b| *b == 0)?;
        let args = bytes[first..]
            .split(|b| *b == 0)
            .skip_while(|s| s.is_empty())
            .take(usize::try_from(argc).ok()?.min(32))
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        Some(Process {
            parent: info.pbi_ppid,
            program,
            started: started(pid)?,
            args,
        })
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use super::*;

    pub(crate) fn now() -> io::Result<u64> {
        Err(io::Error::other("no SSH connection clock on this platform"))
    }

    pub(super) fn process(_: u32, _: Option<u32>) -> Option<Process> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gateway_that_ends_while_it_is_read_does_not_count() {
        let check = |starts: [Option<u64>; 2], executable: io::Result<u8>| {
            let reads = std::cell::Cell::new(0);
            runs_another_binary(
                1,
                || {
                    reads.set(reads.get() + 1);
                    starts[reads.get() - 1]
                },
                || executable,
            )
        };
        let gone = || Err(io::Error::from(io::ErrorKind::NotFound));
        // Still there: its program decides, and one that can't be read is
        // never taken for this one.
        assert!(!check([Some(7), Some(7)], Ok(1)).unwrap());
        assert!(check([Some(7), Some(7)], Ok(2)).unwrap());
        assert!(check([Some(7), Some(7)], gone()).is_err());
        // Ended, or its PID went to another gateway, after the first read.
        for after in [None, Some(8)] {
            assert!(!check([Some(7), after], gone()).unwrap());
            assert!(!check([Some(7), after], Ok(2)).unwrap());
        }
        assert!(!check([None, None], gone()).unwrap());
    }

    #[test]
    fn only_the_matching_privilege_monitor_dates_a_connection() {
        let sshd = |title: &str, started| Process {
            program: "sshd".into(),
            args: vec![title.into()],
            parent: 10,
            started,
        };
        let child = sshd("sshd: root@notty  ", 40);
        assert_eq!(connection_start(20, &child, None), (20, 40));
        for title in [
            "sshd: /usr/sbin/sshd [listener]",
            "sshd: person [priv]",
            "inetd",
        ] {
            assert_eq!(
                connection_start(20, &child, Some(&sshd(title, 5))),
                (20, 40)
            );
        }
        assert_eq!(
            connection_start(20, &child, Some(&sshd("sshd: root [priv] ", 30))),
            (10, 30)
        );
    }

    #[test]
    fn only_an_openssh_connection_serving_commands_has_the_right_title() {
        for program in ["sshd", "sshd-session"] {
            assert!(connection_title(
                program,
                &format!("{program}: person@notty  ")
            ));
            for title in [
                "person [priv]",
                "person@ttys001",
                "/usr/sbin/sshd [listener]",
                "person@notty [listener]",
            ] {
                assert!(!connection_title(program, &format!("{program}: {title}")));
            }
        }
        assert!(!connection_title("other", "other: person@notty"));
    }
}
