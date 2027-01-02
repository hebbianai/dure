//! The starter itself.

use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use dure_code_signature::AuditToken;

use crate::desk::{self, Report};
use crate::order::Order;

/// How long the starter waits for Dure's order before ending on its own.
const ORDER_TIMEOUT: Duration = Duration::from_secs(5);

/// Closes every open file from 3 upwards and puts `/dev/null` in the place of
/// input, output and errors.
pub fn drop_inherited_files() -> io::Result<()> {
    for descriptor in open_descriptors()? {
        if descriptor <= libc::STDERR_FILENO {
            continue;
        }
        // SAFETY: the starter owns no file of its own above stderr when this
        // runs; closing inherited descriptors (and any left open by the
        // startup signature check in Security) leaves the process clean before
        // it asks Dure for an order.
        if unsafe { libc::close(descriptor) } == -1 {
            let error = io::Error::last_os_error();
            if !matches!(error.raw_os_error(), Some(libc::EBADF | libc::EINTR)) {
                return Err(error);
            }
        }
    }
    let null = loop {
        // SAFETY: `/dev/null` is a C string.
        let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDWR) };
        if fd != -1 {
            break fd;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    };
    for target in [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // SAFETY: `null` is open and `target` is 0, 1 or 2.
        while unsafe { libc::dup2(null, target) } == -1 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                if null > libc::STDERR_FILENO {
                    // SAFETY: `null` is above stderr and still open.
                    unsafe { libc::close(null) };
                }
                return Err(error);
            }
        }
    }
    if null > libc::STDERR_FILENO {
        // SAFETY: `null` is above stderr and already duplicated onto 0, 1 and 2.
        unsafe { libc::close(null) };
    }
    Ok(())
}

fn open_descriptors() -> io::Result<Vec<libc::c_int>> {
    use std::mem::{self, MaybeUninit};

    let pid = i32::try_from(std::process::id())
        .map_err(|_| io::Error::other("starter process id does not fit pid_t"))?;
    let record_size = mem::size_of::<libc::proc_fdinfo>();
    let mut capacity = 64_usize;
    loop {
        let mut records = (0..capacity)
            .map(|_| MaybeUninit::<libc::proc_fdinfo>::uninit())
            .collect::<Vec<_>>();
        let buffer_bytes = capacity
            .checked_mul(record_size)
            .and_then(|size| i32::try_from(size).ok())
            .ok_or_else(|| io::Error::other("descriptor census exceeded platform bounds"))?;
        // SAFETY: `records` is writable for `buffer_bytes` and `proc_pidinfo`
        // reports how many complete bytes it initialized.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                records.as_mut_ptr().cast(),
                buffer_bytes,
            )
        };
        if written <= 0 {
            return Err(io::Error::last_os_error());
        }
        let written = written as usize;
        if written % record_size != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "descriptor census returned a partial record",
            ));
        }
        let count = written / record_size;
        if count < capacity {
            return Ok(records
                .into_iter()
                .take(count)
                .map(|record| {
                    // SAFETY: `proc_pidinfo` initialized the first `count` records.
                    unsafe { record.assume_init().proc_fd }
                })
                .collect());
        }
        capacity = capacity
            .checked_mul(2)
            .ok_or_else(|| io::Error::other("descriptor census capacity overflow"))?;
    }
}

/// Asks the Mach service `service` for an order, and starts it when `trusts`
/// accepts who gave it. Starts nothing unless `begins_clean` holds both when it
/// starts and when it takes the order: a starter begins with no other process
/// counted to it. Returns when there was nothing to start. Otherwise it waits
/// for what it started, and then takes its own job out of launchd.
pub fn serve(
    service: &str,
    trusts: impl Fn(&AuditToken) -> bool,
    begins_clean: impl Fn() -> bool,
) -> io::Result<()> {
    if !begins_clean() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "another process is counted to this starter",
        ));
    }
    let Some(given) = desk::ask(service, trusts, Instant::now() + ORDER_TIMEOUT)? else {
        return Ok(());
    };
    // A starter begins with no other process counted to it.
    if !begins_clean() {
        let _ = given.desk.tell(Report::NotStarted(libc::EPERM));
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "another process is counted to this starter",
        ));
    }
    let order = match Order::decode(&given.order) {
        Ok(order) => order,
        Err(error) => {
            let _ = given.desk.tell(Report::NotStarted(libc::EPROTO));
            return Err(error);
        }
    };
    // Dure may have ended by the time there is something to tell. The session
    // goes on without it.
    match start(&order, given.files) {
        Ok(mut host) => {
            let _ = given.desk.tell(Report::Started(host.id()));
            let status = host.wait()?;
            let _ = given.desk.tell(Report::Ended(status));
        }
        Err(error) => {
            let code = error.raw_os_error().unwrap_or(libc::EINVAL);
            let _ = given.desk.tell(Report::NotStarted(code));
        }
    }
    Err(leave(&order.label))
}

/// Starts it in a session of its own, as Dure would. The files are its alone
/// afterwards, so that Dure sees when it closes them.
fn start(order: &Order, files: [OwnedFd; 3]) -> io::Result<Child> {
    let [input, output, errors] = files.map(Stdio::from);
    let mut command = Command::new(&order.program);
    command
        .args(&order.arguments)
        .env_clear()
        .envs(order.environment.iter().map(|(name, value)| (name, value)))
        .current_dir(&order.folder)
        .stdin(input)
        .stdout(output)
        .stderr(errors);
    let (umask, open_files) = (order.umask, order.open_files);
    // SAFETY: only async-signal-safe calls, on this closure's own memory.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            libc::umask(umask as libc::mode_t);
            let mut limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == -1 {
                return Err(io::Error::last_os_error());
            }
            limit.rlim_cur = open_files.min(limit.rlim_max);
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command.spawn()
}

/// Becomes the `launchctl` that takes the ended job out, so that launchd keeps
/// no list of ended sessions. What the session left running stays. Returns
/// only the error when that could not start.
fn leave(label: &str) -> io::Error {
    // SAFETY: getuid has no arguments and cannot fail.
    let job = format!("gui/{}/{label}", unsafe { libc::getuid() });
    Command::new("/bin/launchctl")
        .args(["bootout", &job])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .exec()
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd;

    use super::*;
    use crate::desk::Desk;
    use crate::desk::tests::{order, soon, this_process};

    #[test]
    fn a_starter_with_another_process_counted_to_it_starts_nothing() {
        // The service is never looked up: the starter stops before it.
        let refused = serve("io.hebbian.ade.session-starter.never", |_| true, || false);
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn an_order_is_not_taken_when_a_process_appears_before_it() {
        use std::cell::Cell;
        let desk = Desk::open().unwrap();
        let name = desk.name().to_string();
        let answering = std::thread::spawn(move || {
            let null = std::fs::File::open("/dev/null").unwrap();
            let starter = desk
                .give(&order(), [null.as_fd(); 3], this_process, soon())
                .unwrap();
            desk.hear(&starter, soon()).unwrap()
        });
        // Clean at the start, but another process is counted by the time the
        // order arrives.
        let calls = Cell::new(0u32);
        let refused = serve(&name, this_process, || {
            let n = calls.get();
            calls.set(n + 1);
            n == 0
        });
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(answering.join().unwrap(), Report::NotStarted(libc::EPERM));
    }

    #[test]
    fn an_order_of_another_version_is_refused_at_once() {
        let desk = Desk::open().unwrap();
        let name = desk.name().to_string();
        let serving = std::thread::spawn(move || serve(&name, this_process, || true));
        let null = std::fs::File::open("/dev/null").unwrap();
        let mut later = order().encode().unwrap();
        later[0] = b'2';
        let starter = desk
            .give_bytes(&later, [null.as_fd(); 3], this_process, soon())
            .unwrap();
        assert_eq!(
            desk.hear(&starter, soon()).unwrap(),
            Report::NotStarted(libc::EPROTO)
        );
        assert!(serving.join().unwrap().is_err());
    }
}
