//! The host's socket, Claude's output pipes and signals on macOS and Linux.

use std::fs::{self, File};
use std::io::{self, Read};
use std::net::Shutdown;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, ExitStatus};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub(super) use libc::{SIGHUP, SIGINT, SIGKILL, SIGTERM};

use super::RelayError;

pub(super) type HostReader = UnixStream;
pub(super) type HostWriter = UnixStream;

/// Waits for the host at `path`, which is then free again. The host sees by the
/// socket's owner whose relay it is, so nothing has to be proven to it.
pub(super) fn accept_host(
    path: &Path,
    _capability: &str,
) -> Result<(HostReader, HostWriter), RelayError> {
    let listener = bind_endpoint(path)?;
    let result = listener
        .accept()
        .map_err(|_| RelayError::contract("endpoint_accept_failed"));
    let _ = fs::remove_file(path);
    let (stream, _) = result?;
    Ok((stream.try_clone()?, stream))
}

fn bind_endpoint(path: &Path) -> Result<UnixListener, RelayError> {
    if !path.is_absolute() || fs::symlink_metadata(path).is_ok() {
        return Err(RelayError::contract("endpoint_invalid"));
    }
    let parent = path
        .parent()
        .ok_or_else(|| RelayError::contract("endpoint_parent_invalid"))?;
    let parent = dure_private_files::Entry::at(parent)
        .map_err(|_| RelayError::contract("endpoint_parent_invalid"))?;
    if !parent.metadata().is_dir() || !parent.owner_only() {
        return Err(RelayError::contract("endpoint_parent_unsafe"));
    }
    let listener =
        UnixListener::bind(path).map_err(|_| RelayError::contract("endpoint_bind_failed"))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
        .map_err(|_| RelayError::contract("endpoint_permissions_failed"))?;
    Ok(listener)
}

/// The host has all it needs, and sees the end.
pub(super) fn hang_up(stream: &mut HostWriter) {
    let _ = stream.shutdown(Shutdown::Both);
}

/// The exact direct child a signal goes to.
pub(super) type ClaudeProcess = u32;

pub(super) fn claude_process(child: &Child) -> Result<ClaudeProcess, RelayError> {
    Ok(child.id())
}

pub(super) fn ended_by(status: ExitStatus) -> Option<i32> {
    status.signal()
}

/// The name of a signal that ended a process.
pub(super) fn signal_name(signal: i32) -> Option<&'static str> {
    Some(match signal {
        libc::SIGABRT => "SIGABRT",
        libc::SIGALRM => "SIGALRM",
        libc::SIGBUS => "SIGBUS",
        libc::SIGCHLD => "SIGCHLD",
        libc::SIGCONT => "SIGCONT",
        libc::SIGFPE => "SIGFPE",
        libc::SIGHUP => "SIGHUP",
        libc::SIGILL => "SIGILL",
        libc::SIGINT => "SIGINT",
        libc::SIGIO => "SIGIO",
        libc::SIGKILL => "SIGKILL",
        libc::SIGPIPE => "SIGPIPE",
        libc::SIGPROF => "SIGPROF",
        libc::SIGQUIT => "SIGQUIT",
        libc::SIGSEGV => "SIGSEGV",
        libc::SIGSTOP => "SIGSTOP",
        libc::SIGSYS => "SIGSYS",
        libc::SIGTERM => "SIGTERM",
        libc::SIGTRAP => "SIGTRAP",
        libc::SIGTSTP => "SIGTSTP",
        libc::SIGTTIN => "SIGTTIN",
        libc::SIGTTOU => "SIGTTOU",
        libc::SIGURG => "SIGURG",
        libc::SIGUSR1 => "SIGUSR1",
        libc::SIGUSR2 => "SIGUSR2",
        libc::SIGVTALRM => "SIGVTALRM",
        libc::SIGWINCH => "SIGWINCH",
        libc::SIGXCPU => "SIGXCPU",
        libc::SIGXFSZ => "SIGXFSZ",
        _ => return None,
    })
}

pub(super) fn send_signal(process_id: &ClaudeProcess, signal: i32) -> Result<(), RelayError> {
    // SAFETY: process_id is the exact direct child retained by this relay and
    // signal is selected from the bounded v1 signal vocabulary.
    let result = unsafe { libc::kill(*process_id as libc::pid_t, signal) };
    if result == 0 {
        Ok(())
    } else {
        Err(RelayError::contract("child_signal_failed"))
    }
}

struct OutputPipe {
    file: File,
    /// How many of Claude's bytes the pipe still holds, known once it ended.
    claude_left: Option<usize>,
}

type SharedOutputPipe = Arc<Mutex<OutputPipe>>;

fn lock_output(pipe: &SharedOutputPipe) -> MutexGuard<'_, OutputPipe> {
    pipe.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Claude's stdout or stderr. It reads as ended after the last byte Claude
/// wrote, also while a process Claude started still holds the pipe open.
pub(super) struct ClaudeOutput {
    pipe: SharedOutputPipe,
    /// Hangs up once Claude's end is noted, which wakes a waiting read.
    claude_ended: UnixStream,
}

impl ClaudeOutput {
    fn wait_until_readable(&self) -> io::Result<()> {
        let watch = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut watched = [
            watch(lock_output(&self.pipe).file.as_raw_fd()),
            watch(self.claude_ended.as_raw_fd()),
        ];
        loop {
            // SAFETY: `watched` holds two descriptors that `self` keeps open.
            if unsafe { libc::poll(watched.as_mut_ptr(), 2, -1) } >= 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    /// Reads and drops what other processes write after Claude's own output,
    /// until the last of them closes it. Closing it on them would end them at
    /// their next write, and leaving it unread would block them.
    pub(super) fn discard_the_rest(self) {
        let mut pipe = lock_output(&self.pipe);
        // Before Claude's end is noted, only a pipe everyone closed gets here.
        if pipe.claude_left.is_some() {
            let _ = io::copy(&mut pipe.file, &mut io::sink());
        }
    }
}

impl Read for ClaudeOutput {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.wait_until_readable()?;
        let mut pipe = lock_output(&self.pipe);
        let length = pipe
            .claude_left
            .map_or(buffer.len(), |left| left.min(buffer.len()));
        if length == 0 {
            return Ok(0);
        }
        let read = pipe.file.read(&mut buffer[..length])?;
        if let Some(left) = &mut pipe.claude_left {
            *left -= read;
        }
        Ok(read)
    }
}

/// The one owner of where Claude's output ends. All Claude wrote is in its
/// pipes by the time it is reaped, so what they hold then is the bound: at
/// most one pipe's capacity each, however long another process keeps them
/// open or writes to them. What such a process wrote before that moment
/// cannot be told from Claude's bytes and goes with them.
pub(super) struct ClaudeEnd {
    pipes: [SharedOutputPipe; 2],
    _hangs_up: UnixStream,
}

impl ClaudeEnd {
    pub(super) fn watch(
        stdout: ChildStdout,
        stderr: ChildStderr,
    ) -> io::Result<(ClaudeOutput, ClaudeOutput, Self)> {
        let (hangs_up, claude_ended) = UnixStream::pair()?;
        let pipes = [OwnedFd::from(stdout), stderr.into()].map(|pipe| {
            Arc::new(Mutex::new(OutputPipe {
                file: File::from(pipe),
                claude_left: None,
            }))
        });
        let stdout = ClaudeOutput {
            pipe: Arc::clone(&pipes[0]),
            claude_ended: claude_ended.try_clone()?,
        };
        let stderr = ClaudeOutput {
            pipe: Arc::clone(&pipes[1]),
            claude_ended,
        };
        Ok((
            stdout,
            stderr,
            Self {
                pipes,
                _hangs_up: hangs_up,
            },
        ))
    }

    /// Called as soon as Claude is reaped.
    pub(super) fn note(self) -> io::Result<()> {
        for pipe in &self.pipes {
            let mut pipe = lock_output(pipe);
            let mut held: libc::c_int = 0;
            // SAFETY: FIONREAD writes one c_int for a descriptor `pipe` owns.
            if unsafe { libc::ioctl(pipe.file.as_raw_fd(), libc::FIONREAD, &mut held) } != 0 {
                return Err(io::Error::last_os_error());
            }
            pipe.claude_left = Some(usize::try_from(held).unwrap_or(0));
        }
        Ok(())
    }
}
