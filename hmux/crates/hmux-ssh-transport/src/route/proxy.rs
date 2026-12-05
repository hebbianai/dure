//! A proxy process on one end of a socket pair.
//!
//! The proxy's standard input and output are the child end of a Unix socket
//! pair, as OpenSSH gives its own `ProxyCommand` a pipe. A socket rather than
//! two pipes because both SSH clients need one descriptor they can read and
//! write: libssh2 calls `send` and `recv` on it, and russh takes any duplex
//! stream. The proxy runs in its own process group, so whatever it starts
//! (the hops of a jump chain, a helper of a command) ends with it.

use std::fmt;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// How much of a proxy's standard error is kept: the end, where `ssh` says
/// why it gave up.
const STDERR_TAIL_BYTES: usize = 8 * 1024;
/// How long a failure waits for a proxy that is exiting to finish saying why.
const EXIT_GRACE: Duration = Duration::from_secs(1);
/// Upper bound on `ssh -G` output, which is a few kilobytes.
const MAX_RESOLUTION_BYTES: usize = 256 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// The SSH client's end of a route: a socket whose peer is the proxy.
/// Dropping it, with every [`RouteProcess`] taken from it, ends the proxy.
pub struct ProxyStream {
    socket: UnixStream,
    process: RouteProcess,
}

impl ProxyStream {
    /// A handle that can explain a failure on this stream after the stream
    /// itself has been handed to an SSH client.
    #[must_use]
    pub fn process(&self) -> RouteProcess {
        self.process.clone()
    }

    pub(crate) fn into_async(self) -> io::Result<AsyncProxyStream> {
        self.socket.set_nonblocking(true)?;
        Ok(AsyncProxyStream {
            socket: tokio::net::UnixStream::from_std(self.socket)?,
            _process: self.process,
        })
    }
}

impl AsRawFd for ProxyStream {
    fn as_raw_fd(&self) -> RawFd {
        self.socket.as_raw_fd()
    }
}

/// The running proxy behind a [`ProxyStream`].
#[derive(Clone)]
pub struct RouteProcess(Arc<Running>);

struct Running {
    child: Mutex<Child>,
    stderr: Arc<Mutex<Vec<u8>>>,
    stderr_reader: JoinHandle<()>,
    description: String,
    /// The `-F` profile, which every hop the proxy starts reads.
    _profile: NamedTempFile,
}

impl RouteProcess {
    /// `failure`, with what the proxy wrote to its standard error. Why a route
    /// ended is only ever there: the SSH client over it can only see that its
    /// stream closed.
    pub fn explain(&self, failure: impl fmt::Display) -> String {
        let deadline = Instant::now() + EXIT_GRACE;
        while !self.0.stderr_reader.is_finished() && Instant::now() < deadline {
            thread::sleep(POLL_INTERVAL);
        }
        let stderr = self.0.stderr.lock().unwrap_or_else(PoisonError::into_inner);
        let said = String::from_utf8_lossy(&stderr);
        let lines: Vec<&str> = said
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        match lines.len() {
            0 => failure.to_string(),
            count => format!(
                "{failure} ({}: {})",
                self.0.description,
                lines[count.saturating_sub(3)..].join(" ")
            ),
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let child = self.child.get_mut().unwrap_or_else(PoisonError::into_inner);
        // The leader is not reaped until the wait below, so its group id
        // cannot have been reused yet.
        if let Ok(group) = libc::pid_t::try_from(child.id()) {
            // SAFETY: `killpg` has no memory-safety preconditions.
            unsafe { libc::killpg(group, libc::SIGKILL) };
        }
        let _ = child.wait();
    }
}

/// Starts `command` as the proxy of a new stream.
pub(super) fn spawn(
    mut command: Command,
    description: String,
    profile: NamedTempFile,
) -> io::Result<ProxyStream> {
    let (socket, theirs) = UnixStream::pair()?;
    command
        .stdin(Stdio::from(OwnedFd::from(theirs.try_clone()?)))
        .stdout(Stdio::from(OwnedFd::from(theirs)))
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = command.spawn()?;
    // The command holds the proxy's end of the pair; it must close here, or
    // the stream would never see the proxy go away.
    drop(command);
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let Some(stderr_reader) = child
        .stderr
        .take()
        .and_then(|pipe| read_in_background(pipe, &stderr, STDERR_TAIL_BYTES))
    else {
        end(&mut child);
        return Err(io::Error::other(
            "the proxy's standard error could not be read",
        ));
    };
    Ok(ProxyStream {
        socket,
        process: RouteProcess(Arc::new(Running {
            child: Mutex::new(child),
            stderr,
            stderr_reader,
            description,
            _profile: profile,
        })),
    })
}

/// Runs `command` to completion within `limit` and returns its standard
/// output, or why it gave none.
pub(super) fn output_within(mut command: Command, limit: Duration) -> Result<String, String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let stderr = Arc::new(Mutex::new(Vec::new()));
    let readers = [
        child
            .stdout
            .take()
            .and_then(|pipe| read_in_background(pipe, &stdout, MAX_RESOLUTION_BYTES)),
        child
            .stderr
            .take()
            .and_then(|pipe| read_in_background(pipe, &stderr, MAX_RESOLUTION_BYTES)),
    ];
    let Some(readers) = readers.into_iter().collect::<Option<Vec<_>>>() else {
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
    // The process has exited; its output is complete once the pipes close,
    // unless something it started still holds them.
    while readers.iter().any(|reader| !reader.is_finished()) && Instant::now() < deadline {
        thread::sleep(POLL_INTERVAL);
    }
    let text = |buffer: &Mutex<Vec<u8>>| {
        String::from_utf8_lossy(&buffer.lock().unwrap_or_else(PoisonError::into_inner))
            .trim()
            .to_string()
    };
    if status.success() {
        Ok(text(&stdout))
    } else {
        Err(format!("{status}: {}", text(&stderr)))
    }
}

/// Ends a child that has not been reaped, with everything in its group.
fn end(child: &mut Child) {
    if let Ok(group) = libc::pid_t::try_from(child.id()) {
        // SAFETY: `killpg` has no memory-safety preconditions; the leader is
        // unreaped, so the group id is still this child's.
        unsafe { libc::killpg(group, libc::SIGKILL) };
    }
    let _ = child.wait();
}

/// Reads `pipe` to its end on a thread of its own, into `buffer`.
fn read_in_background(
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

/// A [`ProxyStream`] registered with the Tokio reactor, for russh.
pub(crate) struct AsyncProxyStream {
    socket: tokio::net::UnixStream,
    _process: RouteProcess,
}

impl AsyncRead for AsyncProxyStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_read(context, buffer)
    }
}

impl AsyncWrite for AsyncProxyStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write(context, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    fn proxy(script: &str) -> ProxyStream {
        let profile = NamedTempFile::new().unwrap();
        spawn(shell(script), "ProxyCommand".into(), profile).unwrap()
    }

    /// Whether every process holding the proxy's end of the pair is gone by
    /// `deadline`, read as end-of-stream on a copy of the SSH client's end.
    /// The copy's read timeout is set while the peer is alive: macOS refuses
    /// socket options once the peer has closed.
    fn peers_gone_by(watch: &UnixStream, deadline: Instant) -> bool {
        loop {
            match (&*watch).read(&mut [0_u8; 1]) {
                Ok(0) => return true,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) && Instant::now() < deadline => {}
                _ => return false,
            }
        }
    }

    #[test]
    fn the_stream_is_the_proxys_standard_input_and_output() {
        let mut stream = proxy("printf 'SSH-2.0-banner\\n'; exec cat");
        let mut banner = [0_u8; 15];
        stream.socket.read_exact(&mut banner).unwrap();
        assert_eq!(&banner, b"SSH-2.0-banner\n");
        stream.socket.write_all(b"echoed").unwrap();
        let mut echoed = [0_u8; 6];
        stream.socket.read_exact(&mut echoed).unwrap();
        assert_eq!(&echoed, b"echoed");
    }

    #[test]
    fn ending_the_stream_ends_the_proxy_and_what_it_started() {
        // The background sleep holds the proxy's end of the pair too, so the
        // stream only ends if the whole group does.
        let stream = proxy("sleep 60 & exec sleep 60");
        let watch = stream.socket.try_clone().unwrap();
        watch
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let process = stream.process();
        drop(stream);
        assert!(
            !peers_gone_by(&watch, Instant::now() + Duration::from_millis(200)),
            "a handle still holds the proxy"
        );
        drop(process);
        assert!(peers_gone_by(
            &watch,
            Instant::now() + Duration::from_secs(5)
        ));
    }

    #[test]
    fn a_failure_is_explained_by_what_the_proxy_said() {
        let stream = proxy(
            "echo 'early noise' >&2; echo >&2; echo 'Connecting to bastion' >&2; \
             echo 'No ED25519 host key is known for bastion.' >&2; \
             echo 'Host key verification failed.' >&2; exit 255",
        );
        let explained = stream.process().explain("handshake: connection closed");
        assert_eq!(
            explained,
            "handshake: connection closed (ProxyCommand: Connecting to bastion \
             No ED25519 host key is known for bastion. Host key verification failed.)"
        );
        let quiet = proxy("exit 1");
        assert_eq!(quiet.process().explain("closed"), "closed");
    }

    #[test]
    fn keeps_only_the_end_of_a_long_standard_error() {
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
}
