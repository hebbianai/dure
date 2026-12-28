//! The keyring v1 API initializes Secret Service once per process. Neither
//! a failed initialization nor a disconnected store can be reset through it.
//! After a disconnect, give each request a fresh instance of that same API
//! in a short-lived copy of this executable, without starting the app.

use dure_hub_protocol::secret::MAX_VALUE_BYTES;
use keyring::{Error, Result};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

// The first byte of a reply and the worker's exit code must agree.
const OK: u8 = 0;
const MISSING: u8 = 10;
const UNAVAILABLE: u8 = 11;
const MAX_HEADER_BYTES: usize = 4096;
#[cfg(test)]
const WORKER_ENV: &str = "DURE_TEST_KEYRING_WORKER";

pub(crate) struct Entry<'a> {
    service: &'static str,
    name: &'a str,
}

#[derive(Serialize, Deserialize)]
enum Operation {
    Read,
    Write(usize),
    Delete,
}

impl Operation {
    fn perform(&self, service: &str, name: &str, input: &[u8]) -> Result<Vec<u8>> {
        let entry = keyring::Entry::new(service, name)?;
        match self {
            Self::Read => entry.get_secret(),
            Self::Write(_) => entry.set_secret(input).map(|()| Vec::new()),
            Self::Delete => entry.delete_credential().map(|()| Vec::new()),
        }
    }

    fn reply(&self, code: Option<i32>, bytes: &[u8]) -> Result<Vec<u8>> {
        let Some((&tag, body)) = bytes.split_first() else {
            return Err(Error::NoDefaultStore);
        };
        if code != Some(i32::from(tag)) {
            return Err(Error::NoDefaultStore);
        }
        match tag {
            OK if body.is_empty() || matches!(self, Self::Read) => Ok(body.to_vec()),
            MISSING if body.is_empty() => Err(Error::NoEntry),
            UNAVAILABLE => {
                let message = std::str::from_utf8(body).map_err(|_| Error::NoDefaultStore)?;
                Err(Error::PlatformFailure(message.into()))
            }
            _ => Err(Error::NoDefaultStore),
        }
    }
}

impl<'a> Entry<'a> {
    pub(crate) fn new(service: &'static str, name: &'a str) -> Self {
        Self { service, name }
    }

    pub(crate) fn get_secret(&self) -> Result<Vec<u8>> {
        self.request(Operation::Read, &[])
    }

    pub(crate) fn get_password(&self) -> Result<String> {
        String::from_utf8(self.get_secret()?)
            .map_err(|error| Error::BadEncoding(error.into_bytes()))
    }

    pub(crate) fn set_password(&self, password: &str) -> Result<()> {
        self.set_secret(password.as_bytes())
    }

    pub(crate) fn set_secret(&self, secret: &[u8]) -> Result<()> {
        self.request(Operation::Write(secret.len()), secret)
            .map(|_| ())
    }

    pub(crate) fn delete_credential(&self) -> Result<()> {
        self.request(Operation::Delete, &[]).map(|_| ())
    }

    fn request(&self, operation: Operation, input: &[u8]) -> Result<Vec<u8>> {
        static DISCONNECTED: AtomicBool = AtomicBool::new(false);
        if !DISCONNECTED.load(Ordering::Relaxed) {
            let result = operation.perform(self.service, self.name, input);
            if !result.as_ref().is_err_and(disconnected) {
                return result;
            }
            DISCONNECTED.store(true, Ordering::Relaxed);
        }
        self.fresh_store(operation, input)
            .map_err(|error| Error::PlatformFailure(Box::new(error)))?
    }

    fn fresh_store(&self, operation: Operation, input: &[u8]) -> io::Result<Result<Vec<u8>>> {
        // Keep both the name and the secret out of arguments, the environment
        // and files. EOF by itself is never evidence that an item is absent.
        let (mut socket, child_socket) = UnixStream::pair()?;
        let mut command = Command::new("/proc/self/exe");
        #[cfg(not(test))]
        command.arg("--dure-keyring");
        #[cfg(test)]
        command
            .args(["--exact", "keystore::linux::worker", "--ignored"])
            .env(WORKER_ENV, "1");
        let child = command
            .stdin(OwnedFd::from(child_socket))
            .stdout(Stdio::null())
            .spawn()?;
        drop(command);
        let answer = (|| {
            serde_json::to_writer(&socket, &(&operation, self.service, &self.name))?;
            socket.write_all(b"\n")?;
            socket.write_all(input)?;
            socket.shutdown(Shutdown::Write)?;
            read_frame(&socket, MAX_VALUE_BYTES + 1)
        })();
        drop(socket);
        let status = reap(child, answer.is_err())?;
        let bytes = answer?;
        Ok(operation.reply(status.code(), &bytes))
    }
}

fn reap(mut child: Child, failed: bool) -> io::Result<ExitStatus> {
    if failed {
        let _ = child.kill();
    }
    child.wait()
}

// SearchItems is the first call for every operation, including writes
// and deletes. A stale connection fails there, before changing any item.
// A refusal, server error or timeout must not cause a second attempt.
fn disconnected(error: &Error) -> bool {
    match error {
        Error::NoDefaultStore => true,
        Error::PlatformFailure(error) => error.source().is_some_and(|cause| {
            // Secret Service exposes ZbusFdo directly and Zbus through zbus::Error.
            match cause.downcast_ref::<zbus::Error>() {
                Some(zbus::Error::InputOutput(io)) => io.kind() != io::ErrorKind::TimedOut,
                Some(zbus::Error::FDO(error)) => {
                    matches!(**error, zbus::fdo::Error::Disconnected(_))
                }
                _ => matches!(
                    cause.downcast_ref::<zbus::fdo::Error>(),
                    Some(zbus::fdo::Error::Disconnected(_))
                ),
            }
        }),
        _ => false,
    }
}

pub(crate) fn is_worker_invocation(mut args: impl Iterator<Item = std::ffi::OsString>) -> bool {
    args.next().as_deref() == Some(std::ffi::OsStr::new("--dure-keyring")) && args.next().is_none()
}

impl super::Keystore {
    /// Handle a private keyring request before any desktop startup.
    pub(crate) fn run_keyring_worker() -> ! {
        std::process::exit(serve().unwrap_or(1))
    }
}

fn read_frame(reader: impl Read, limit: usize) -> io::Result<Zeroizing<Vec<u8>>> {
    // Read one byte past the limit to distinguish an oversized frame from EOF.
    let mut bytes = Zeroizing::new(Vec::with_capacity(limit + 1));
    reader.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

fn is_parent(peer: nix::sys::socket::UnixCredentials) -> bool {
    // SAFETY: both calls take no arguments and read the caller's process credentials.
    unsafe { peer.pid() == libc::getppid() && peer.uid() == libc::geteuid() }
}

fn request_socket(input: impl AsFd) -> io::Result<UnixStream> {
    let fd = input.as_fd();
    // SAFETY: fd stays open during fcntl. The clone is already close-on-exec,
    // but the original stdin must not escape into a Secret Service helper either.
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let socket = UnixStream::from(fd.try_clone_to_owned()?);
    // Only bound the worker's request read. Unlocking may need user input.
    socket.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
    Ok(socket)
}

fn write_reply(mut socket: &UnixStream, status: u8, body: &[u8]) -> io::Result<i32> {
    socket.write_all(&[status])?;
    socket.write_all(body)?;
    socket.shutdown(Shutdown::Write)?;
    Ok(i32::from(status))
}

fn serve() -> io::Result<i32> {
    use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};

    let socket = request_socket(io::stdin())?;
    let peer = getsockopt(&socket, PeerCredentials)?;
    if !is_parent(peer)
        || !same_file::is_same_file(format!("/proc/{}/exe", peer.pid()), "/proc/self/exe")?
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let request = read_frame(&socket, MAX_VALUE_BYTES + MAX_HEADER_BYTES)?;
    let end = request
        .iter()
        .take(MAX_HEADER_BYTES)
        .position(|&byte| byte == b'\n')
        .ok_or(io::ErrorKind::InvalidData)?;
    let (operation, service, name): (Operation, String, String) =
        serde_json::from_slice(&request[..end])?;
    let secret = &request[end + 1..];
    let expected = match operation {
        Operation::Write(size) => size,
        Operation::Read | Operation::Delete => 0,
    };
    if expected > MAX_VALUE_BYTES || expected != secret.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    match operation.perform(&service, &name, secret) {
        Ok(bytes) => write_reply(&socket, OK, &Zeroizing::new(bytes)),
        Err(Error::NoEntry) => write_reply(&socket, MISSING, &[]),
        Err(error) => {
            // Entry::new hides the reason initialization failed. Forward the
            // actual transport failure to callers that display it (SSH).
            let message = match keyring::Entry::store_status()
                .as_ref()
                .err()
                .unwrap_or(&error)
            {
                Error::PlatformFailure(cause) => cause.to_string(),
                other => other.to_string(),
            };
            write_reply(&socket, UNAVAILABLE, message.as_bytes())
        }
    }
}

#[test]
#[ignore = "entry point for a single private keyring request"]
fn worker() {
    if std::env::var_os(WORKER_ENV).as_deref() != Some(std::ffi::OsStr::new("1")) {
        return;
    }
    super::Keystore::run_keyring_worker()
}

#[cfg(test)]
mod tests;
