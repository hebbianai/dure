//! Whether a process, or every process of a group, has ended: for the tests
//! that watch what a route or a Host started end with it.
//!
//! A process that has ended stays a zombie until its parent reaps it. The Hmux
//! test guardian adopts orphans as a Linux child subreaper and does not reap
//! them while the tests run, so signal 0 still finds them there: on Linux a
//! zombie has ended. macOS refuses signal 0 (`EPERM`) for a group whose last
//! processes have ended and are not reaped yet, so there only "no such
//! process" is an answer.

use std::thread;
use std::time::{Duration, Instant};

/// Whether `pid` (or, negative, every process of the group `-pid`) has ended
/// by `deadline`.
pub fn gone_by(pid: i32, deadline: Instant) -> bool {
    loop {
        if gone(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn gone(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process or group exists.
    if unsafe { libc::kill(pid, 0) } != 0 {
        return std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    }
    only_zombies_left(pid)
}

#[cfg(target_os = "linux")]
fn only_zombies_left(pid: i32) -> bool {
    if pid > 0 {
        return stat(pid).is_none_or(|(state, _)| ended(&state));
    }
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return false;
    };
    processes
        .flatten()
        .filter_map(|process| process.file_name().to_str()?.parse().ok())
        .filter_map(stat)
        .all(|(state, group)| group != -pid || ended(&state))
}

#[cfg(not(target_os = "linux"))]
fn only_zombies_left(_pid: i32) -> bool {
    false
}

/// A process's state letter and group, or nothing once it is gone.
#[cfg(target_os = "linux")]
fn stat(pid: i32) -> Option<(String, i32)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // `pid (name) state parent group ...`: the name can hold spaces and `)`.
    let (_, fields) = stat.rsplit_once(')')?;
    let mut fields = fields.split_whitespace();
    let state = fields.next()?.to_owned();
    let group = fields.nth(1)?.parse().ok()?;
    Some((state, group))
}

#[cfg(target_os = "linux")]
fn ended(state: &str) -> bool {
    matches!(state, "Z" | "X")
}
