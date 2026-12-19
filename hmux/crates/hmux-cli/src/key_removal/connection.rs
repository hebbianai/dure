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
    for pid in local_process_ids()? {
        let Ok(pid) = u32::try_from(pid) else {
            continue;
        };
        let Some(process) = platform::process(pid, Some(uid)) else {
            continue;
        };
        if process
            .args
            .get(1)
            .is_some_and(|arg| arg == "mobile-gateway")
            && !process
                .args
                .iter()
                .any(|arg| arg == "--login" || arg.starts_with("--login="))
            && HeldLocalProcess::hold(pid)?.executable()? != this
        {
            return Ok(true);
        }
    }
    Ok(false)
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
    Some(Identity {
        pid,
        started: process.started,
        connection_started: platform::connection_start(&process)?,
    })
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

    // The monitor belongs to this connection from before authentication.
    // The same-user child that serves channels can be forked later.
    pub(super) fn connection_start(process: &Process) -> Option<u64> {
        let (monitor, _, started) = stat(process.parent)?;
        (monitor == process.program && started <= process.started).then_some(started)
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

    pub(super) fn connection_start(process: &Process) -> Option<u64> {
        // Remote Login's monitor may belong to root.
        Some(started(process.parent.try_into().ok()?).unwrap_or(process.started))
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
    pub(super) fn connection_start(_: &Process) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
