//! The keyring v1 API initializes Secret Service once per process. Neither
//! a failed initialization nor a disconnected store can be reset through it.
//! After a disconnect, give each request a fresh instance of that same API
//! in a short-lived copy of this executable, without starting the app.

use keyring::{Error, Result};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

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
        command.args(["--exact", "keystore::linux::worker", "--ignored"]);
        let mut child = command
            .stdin(OwnedFd::from(child_socket))
            .stdout(Stdio::null())
            .spawn()?;
        drop(command);
        let answer = (|| {
            serde_json::to_writer(&socket, &(operation, self.service, &self.name))?;
            socket.write_all(b"\n")?;
            socket.write_all(input)?;
            socket.shutdown(Shutdown::Write)?;
            let mut bytes = Vec::new();
            socket.read_to_end(&mut bytes)?;
            Ok::<_, io::Error>(bytes)
        })();
        drop(socket);
        let status = child.wait()?;
        let bytes = answer?;
        match status.code() {
            Some(0) => Ok(Ok(bytes)),
            Some(MISSING) => Ok(Err(Error::NoEntry)),
            Some(UNAVAILABLE) => Ok(Err(Error::PlatformFailure(
                String::from_utf8_lossy(&bytes).into_owned().into(),
            ))),
            _ => Ok(Err(Error::NoDefaultStore)),
        }
    }
}

// SearchItems is the first call for every operation, including writes
// and deletes. A stale connection fails there, before changing any item.
// A refusal, server error or timeout must not cause a second attempt.
fn disconnected(error: &Error) -> bool {
    match error {
        Error::NoDefaultStore => true,
        Error::PlatformFailure(error) => match error
            .source()
            .and_then(|e| e.downcast_ref::<zbus::Error>())
        {
            Some(zbus::Error::InputOutput(io)) => io.kind() != io::ErrorKind::TimedOut,
            Some(zbus::Error::FDO(error)) => matches!(**error, zbus::fdo::Error::Disconnected(_)),
            _ => false,
        },
        _ => false,
    }
}

const MISSING: i32 = 10;
const UNAVAILABLE: i32 = 11;

impl super::Keystore {
    /// Handle a private keyring request before any desktop startup.
    pub fn run_keyring_worker() -> ! {
        std::process::exit(serve().unwrap_or(1))
    }
}

fn serve() -> io::Result<i32> {
    use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};

    let mut socket = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    let peer = getsockopt(&socket, PeerCredentials)?;
    if !same_file::is_same_file(format!("/proc/{}/exe", peer.pid()), "/proc/self/exe")? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut request = Zeroizing::new(Vec::new());
    socket.read_to_end(&mut request)?;
    let end = request
        .iter()
        .position(|&byte| byte == b'\n')
        .ok_or(io::ErrorKind::InvalidData)?;
    let (operation, service, name): (Operation, &str, &str) =
        serde_json::from_slice(&request[..end])?;
    let secret = &request[end + 1..];
    if matches!(operation, Operation::Write(size) if size != secret.len()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    match operation.perform(service, name, secret) {
        Ok(bytes) => {
            socket.write_all(&Zeroizing::new(bytes))?;
            Ok(0)
        }
        Err(Error::NoEntry) => Ok(MISSING),
        Err(error) => {
            // Entry::new hides the reason initialization failed. Forward the
            // actual transport failure to callers that display it (SSH).
            match keyring::Entry::store_status()
                .as_ref()
                .err()
                .unwrap_or(&error)
            {
                Error::PlatformFailure(cause) => write!(socket, "{cause}")?,
                other => write!(socket, "{other}")?,
            }
            Ok(UNAVAILABLE)
        }
    }
}

#[test]
#[ignore = "entry point for a single private keyring request"]
fn worker() {
    super::Keystore::run_keyring_worker()
}
