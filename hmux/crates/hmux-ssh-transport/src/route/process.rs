//! Bounded child processes for a route: `ssh -G`, and the proxy's output.
//!
//! On Unix every child gets its own process group, so ending it also ends
//! whatever it started (a `Match exec` command, the hops of a jump chain).

use std::io::{self, Read};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How long standard error may still arrive once a command has exited.
const STDERR_GRACE: Duration = Duration::from_millis(200);
/// Upper bound on `ssh -G` output, which is a few kilobytes.
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(5);
/// How long a killed proxy may take to go.
#[cfg(unix)]
const END_GRACE: Duration = Duration::from_secs(1);

/// Puts `command`'s child in a process group of its own, or on Windows gives
/// it no console window.
pub(super) fn isolate(command: &mut Command) -> &mut Command {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
    }
    command
}

/// Runs `command` to completion within `limit` and returns its standard
/// output, or why it gave none.
pub(super) fn output_within(command: Command, limit: Duration) -> Result<String, String> {
    let finished = run_within(command, limit, MAX_OUTPUT_BYTES)?;
    if finished.status.success() {
        Ok(finished.stdout)
    } else {
        Err(format!("{}: {}", finished.status, finished.stderr))
    }
}

/// What a child that ran to completion wrote, each output trimmed.
#[derive(Debug)]
pub(super) struct Finished {
    pub(super) status: ExitStatus,
    pub(super) stdout: String,
    pub(super) stderr: String,
}

/// Runs `command` to completion within `limit`, whatever its exit status. A
/// standard output longer than `max_output` bytes, still open when the time is
/// up, or not readable to its end is an error rather than part of an answer.
/// Standard error is what has arrived by then: something the command started,
/// such as a `Match exec` command left running, may still hold it.
pub(super) fn run_within(
    mut command: Command,
    limit: Duration,
    max_output: usize,
) -> Result<Finished, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    isolate(&mut command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            not_found(&program)
        } else {
            error.to_string()
        }
    })?;
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let unread = Arc::new(AtomicBool::new(false));
    let readers = (
        child
            .stdout
            .take()
            .and_then(|pipe| read_whole(pipe, &stdout, max_output, &unread)),
        child
            .stderr
            .take()
            .and_then(|pipe| read_whole(pipe, &stderr, max_output, &Arc::default())),
    );
    let (Some(output_reader), Some(error_reader)) = readers else {
        end(&mut child);
        return Err("its output could not be read".into());
    };
    let deadline = Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL_INTERVAL),
            Ok(None) => {
                end(&mut child);
                return Err(format!("no answer within {limit:?}"));
            }
            Err(error) => {
                end(&mut child);
                return Err(error.to_string());
            }
        }
    };
    // The process has exited; its output is complete once the pipe closes,
    // unless something it started still holds it.
    while !output_reader.is_finished() && Instant::now() < deadline {
        thread::sleep(POLL_INTERVAL);
    }
    if !output_reader.is_finished() {
        return Err(format!("its output was still open after {limit:?}"));
    }
    // A moment for the reason a command failed with, unless something it
    // started holds standard error open.
    let stderr_deadline = (Instant::now() + STDERR_GRACE).min(deadline);
    while !error_reader.is_finished() && Instant::now() < stderr_deadline {
        thread::sleep(POLL_INTERVAL);
    }
    if unread.load(Ordering::Relaxed) {
        return Err(format!(
            "its output was longer than {max_output} bytes, or could not be read to its end"
        ));
    }
    let text = |buffer: &Mutex<Vec<u8>>| {
        String::from_utf8_lossy(&buffer.lock().unwrap_or_else(PoisonError::into_inner))
            .trim()
            .to_string()
    };
    Ok(Finished {
        status,
        stdout: text(&stdout),
        stderr: text(&stderr),
    })
}

/// Why `program` could not be run, where it is not installed.
pub(super) fn not_found(program: &str) -> String {
    format!("{program} was not found")
}

/// Reads `pipe` to its end on a thread of its own, into `buffer` while it
/// holds at most `limit` bytes, and marks `unread` past that or when reading
/// fails.
fn read_whole(
    pipe: impl Read + Send + 'static,
    buffer: &Arc<Mutex<Vec<u8>>>,
    limit: usize,
    unread: &Arc<AtomicBool>,
) -> Option<JoinHandle<()>> {
    let buffer = Arc::clone(buffer);
    let unread = Arc::clone(unread);
    thread::Builder::new()
        .name("hmux-ssh-route-output".to_string())
        .spawn(move || {
            let mut source = pipe;
            let mut chunk = [0_u8; 4096];
            loop {
                match source.read(&mut chunk) {
                    Ok(0) => return,
                    Ok(read) => {
                        let mut buffer = buffer.lock().unwrap_or_else(PoisonError::into_inner);
                        // Once a chunk is left out, so is the rest, so the
                        // text kept has no gap.
                        if unread.load(Ordering::Relaxed) || buffer.len() + read > limit {
                            unread.store(true, Ordering::Relaxed);
                        } else {
                            buffer.extend_from_slice(&chunk[..read]);
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => {
                        unread.store(true, Ordering::Relaxed);
                        return;
                    }
                }
            }
        })
        .ok()
}

/// Ends a child that has not been reaped, with everything in its group.
pub(super) fn end(child: &mut Child) {
    kill(child);
    let _ = child.wait();
}

/// [`end`], waiting no longer than [`END_GRACE`]. A proxy that runs as another
/// user (`ProxyCommand sudo …`) can't be killed and only ends by itself, as its
/// input does; it is reaped in the background then.
#[cfg(unix)]
pub(super) fn end_soon(mut child: Child) {
    kill(&mut child);
    if !ended_within(&mut child, END_GRACE) {
        let _ = thread::Builder::new()
            .name("hmux-ssh-route-reap".to_string())
            .spawn(move || child.wait());
    }
}

fn kill(child: &mut Child) {
    #[cfg(unix)]
    if let Ok(group) = libc::pid_t::try_from(child.id()) {
        // SAFETY: `killpg` has no memory-safety preconditions; the leader is
        // unreaped, so the group id is still this child's.
        unsafe { libc::killpg(group, libc::SIGKILL) };
    }
    #[cfg(not(unix))]
    let _ = child.kill();
}

/// Whether `child` is over, and reaped, within `limit`.
#[cfg(unix)]
fn ended_within(child: &mut Child, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    while matches!(child.try_wait(), Ok(None)) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(POLL_INTERVAL);
    }
    true
}

/// Reads `pipe` to its end on a thread of its own, into `buffer`.
#[cfg(unix)]
pub(super) fn read_in_background(
    pipe: impl Read + Send + 'static,
    buffer: &Arc<Mutex<Vec<u8>>>,
    limit: usize,
) -> Option<JoinHandle<()>> {
    let buffer = Arc::clone(buffer);
    thread::Builder::new()
        .name("hmux-ssh-route-output".to_string())
        .spawn(move || keep_tail(pipe, &buffer, limit))
        .ok()
}

/// Reads `source` to its end, keeping at most the last `limit` bytes.
#[cfg(unix)]
fn keep_tail(mut source: impl Read, buffer: &Mutex<Vec<u8>>, limit: usize) {
    let mut chunk = [0_u8; 4096];
    loop {
        match source.read(&mut chunk) {
            Ok(0) => return,
            Ok(read) => {
                let mut buffer = buffer.lock().unwrap_or_else(PoisonError::into_inner);
                buffer.extend_from_slice(&chunk[..read]);
                let excess = buffer.len().saturating_sub(limit);
                buffer.drain(..excess);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn output_past_the_limit_is_left_out_with_all_that_follows() {
        let pipe = io::Cursor::new(vec![b'a'; 10])
            .chain(io::Cursor::new(vec![b'b'; 20]))
            .chain(io::Cursor::new(vec![b'c'; 5]));
        let buffer = Arc::default();
        let unread = Arc::default();

        read_whole(pipe, &buffer, 16, &unread)
            .unwrap()
            .join()
            .unwrap();

        assert_eq!(*buffer.lock().unwrap(), vec![b'a'; 10]);
        assert!(unread.load(Ordering::Relaxed));
    }

    #[test]
    fn keeps_only_the_end_of_a_long_output() {
        let buffer = Mutex::new(Vec::new());
        keep_tail(io::Cursor::new(vec![b'x'; 10_000]), &buffer, 16);
        assert_eq!(buffer.lock().unwrap().len(), 16);
    }

    #[test]
    fn bounded_output_reports_status_and_refuses_a_hang() {
        assert_eq!(
            output_within(shell("echo resolved"), Duration::from_secs(5)).unwrap(),
            "resolved"
        );
        let failed = output_within(
            shell("echo bad option >&2; exit 255"),
            Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(
            failed.contains("255") && failed.contains("bad option"),
            "{failed}"
        );
        let started = Instant::now();
        let hung = output_within(shell("sleep 30"), Duration::from_millis(200)).unwrap_err();
        assert!(hung.contains("no answer"), "{hung}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn an_answer_past_its_limit_or_still_open_is_an_error() {
        let long = run_within(
            shell("head -c 5000 /dev/zero"),
            Duration::from_secs(5),
            4096,
        )
        .unwrap_err();
        assert!(long.contains("longer than 4096 bytes"), "{long}");
        let held = run_within(
            shell("(sleep 2 &); echo started"),
            Duration::from_millis(300),
            4096,
        )
        .unwrap_err();
        assert!(held.contains("still open"), "{held}");
        // Something left running that holds only standard error is no reason.
        let finished = run_within(
            shell("(sleep 2 >/dev/null &); echo resolved"),
            Duration::from_millis(300),
            4096,
        )
        .unwrap();
        assert_eq!(finished.stdout, "resolved");
        let missing = run_within(
            Command::new("/nonexistent/ssh-keygen"),
            Duration::from_secs(1),
            4096,
        )
        .unwrap_err();
        assert_eq!(missing, "/nonexistent/ssh-keygen was not found");
    }

    /// What a proxy that can't be killed looks like: still there afterwards.
    #[test]
    fn a_child_that_stays_is_not_waited_for() {
        let mut staying = shell("exec sleep 30").spawn().unwrap();
        assert!(!ended_within(&mut staying, Duration::from_millis(50)));
        staying.kill().unwrap();
        assert!(ended_within(&mut staying, Duration::from_secs(5)));
    }

    #[test]
    fn a_missing_client_is_an_error_not_a_guess() {
        let missing = Command::new("/nonexistent/ssh");
        assert!(output_within(missing, Duration::from_secs(1)).is_err());
    }
}
