//! The PTY spawner closes all inherited descriptors above stderr. Rendezvous
//! in the Host's private runtime directory, then unlink the empty FIFO before
//! sending any bytes. Only the two open pipe ends survive the unlink.
use super::POLL_INTERVAL;
use hmux_runtime_contract::PrivateLaunchInput;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;
use std::time::Instant;

const CHUNK: usize = 4096;

fn check_deadline(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "managed provider input timed out",
        ));
    }
    Ok(())
}

pub(super) struct Receiver {
    fifo: File,
    bytes: Vec<u8>,
    expected: usize,
    deadline: Instant,
}

impl Receiver {
    /// Called in the gate before taking the status lock, so an armed gate always
    /// has a reader. A missing writer cannot hang arming or Host-death detection.
    pub(super) fn open(path: &Path, expected: usize) -> io::Result<Self> {
        if !(1..=PrivateLaunchInput::MAX_BYTES).contains(&expected) {
            return Err(io::Error::other("invalid managed provider input length"));
        }
        let name = CString::new(path.as_os_str().as_encoded_bytes())?;
        // SAFETY: the nul-terminated path is live for the call. Creation is exclusive.
        if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let fifo = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)?;
        Ok(Self {
            fifo,
            bytes: Vec::with_capacity(expected),
            expected,
            deadline: Instant::now() + hmux_client::HOST_START_TIMEOUT,
        })
    }

    /// A FIFO with no writer can report EOF even before the Host connects.
    /// Only the release marker makes EOF conclusive.
    pub(super) fn drain(&mut self) -> io::Result<bool> {
        let mut chunk = [0; CHUNK];
        loop {
            check_deadline(self.deadline)?;
            match self.fifo.read(&mut chunk) {
                Ok(0) => return Ok(true),
                Ok(n) if self.bytes.len() + n <= self.expected => {
                    self.bytes.extend_from_slice(&chunk[..n])
                }
                Ok(_) => return Err(io::Error::other("excess managed provider input")),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn receive(mut self) -> io::Result<Vec<u8>> {
        if !self.drain()? || self.bytes.len() != self.expected {
            return Err(io::Error::other("incomplete managed provider input"));
        }
        Ok(self.bytes)
    }

    pub(super) fn finish(self) -> io::Result<File> {
        let pipe = anonymous_pipe(&self.receive()?)?;
        inherit(&pipe)?;
        Ok(pipe)
    }
}

pub(super) fn send(path: &Path, input: &PrivateLaunchInput, deadline: Instant) -> io::Result<()> {
    let mut writer = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if !writer.metadata()?.file_type().is_fifo() {
        return Err(io::Error::other("expected a provider input pipe"));
    }
    fs::remove_file(path)?;
    let mut bytes = input.as_bytes();
    while !bytes.is_empty() {
        check_deadline(deadline)?;
        match writer.write(&bytes[..bytes.len().min(CHUNK)]) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => bytes = &bytes[n..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(POLL_INTERVAL)
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

// Only a complete, writerless anonymous pipe crosses exec. It can also be
// opened by a provider that reads its input from /dev/fd/3.
fn anonymous_pipe(bytes: &[u8]) -> io::Result<File> {
    let mut pair = [-1; 2];
    // SAFETY: pipe initializes both slots on success in this single-threaded gate.
    if unsafe { libc::pipe(pair.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: each new descriptor is owned by exactly one File.
    let (reader, mut writer) = unsafe { (File::from_raw_fd(pair[0]), File::from_raw_fd(pair[1])) };
    let fd = writer.as_raw_fd();
    // SAFETY: fd is the new pipe's write end. Fail if the input cannot be
    // queued in full before exec, without waiting on the provider.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    #[cfg(target_os = "linux")]
    {
        // A busy Linux user may have only two pages per pipe. Reserve the
        // validated payload before exec. On refusal no provider runs.
        // SAFETY: fd is an open pipe and the byte bound fits a c_int.
        unsafe {
            if libc::fcntl(fd, libc::F_GETPIPE_SZ) < bytes.len() as libc::c_int
                && libc::fcntl(fd, libc::F_SETPIPE_SZ, bytes.len() as libc::c_int) < 0
            {
                return Err(io::Error::last_os_error());
            }
        }
    }
    writer.write_all(bytes)?;
    Ok(reader)
}

/// The FIFO reserved descriptor 3 before the status lock. Leave only
/// descriptor 3 across exec, with the PTY intact.
fn inherit(reader: &File) -> io::Result<()> {
    let fd = reader.as_raw_fd();
    // SAFETY: the source is live, and descriptor 3 belongs to this wrapper.
    let result = unsafe {
        if fd == 3 {
            libc::fcntl(fd, libc::F_SETFD, 0)
        } else {
            if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
                return Err(io::Error::last_os_error());
            }
            libc::dup2(fd, 3)
        }
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected() -> (Receiver, File) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("input");
        let receiver = Receiver::open(&path, 3).unwrap();
        let writer = File::options().write(true).open(&path).unwrap();
        (receiver, writer)
    }

    #[test]
    fn release_requires_exact_input_and_eof() {
        for partial in ["ab", "abcd"] {
            let (receiver, mut writer) = connected();
            writer.write_all(partial.as_bytes()).unwrap();
            drop(writer);
            assert!(receiver.receive().is_err());
        }
        let (mut receiver, mut writer) = connected();
        writer.write_all(b"abc").unwrap();
        assert!(!receiver.drain().unwrap());
        assert!(receiver.receive().is_err());
    }

    #[test]
    fn deadline_holds_even_if_all_bytes_are_available() {
        let (mut receiver, mut writer) = connected();
        writer.write_all(b"abc").unwrap();
        drop(writer);
        receiver.deadline = Instant::now();
        assert_eq!(
            receiver.receive().unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
    }
}
