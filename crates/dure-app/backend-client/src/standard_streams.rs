//! The standard streams a program was started with.

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd as _, RawFd};

/// Puts `/dev/null` where one of this process's standard streams is a socket.
/// The unnamed pair that Node gives a child for its output stays. For the very
/// start of a program, before anything else uses them.
pub fn drop_sockets() {
    for stream in [libc::STDIN_FILENO, libc::STDOUT_FILENO, libc::STDERR_FILENO] {
        // Nothing to tell a failure to: the streams are what would say it.
        let _ = drop_socket(stream);
    }
}

fn drop_socket(stream: RawFd) -> io::Result<()> {
    if !is_socket(stream) || is_unnamed_pair(stream) {
        return Ok(());
    }
    let null = File::options().read(true).write(true).open("/dev/null")?;
    // SAFETY: both descriptors are open, and dup2 closes the one it replaces.
    if unsafe { libc::dup2(null.as_raw_fd(), stream) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn is_socket(stream: RawFd) -> bool {
    // SAFETY: `stat` is plain data, and fstat fills it when it answers 0.
    unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        libc::fstat(stream, &mut stat) == 0 && stat.st_mode & libc::S_IFMT == libc::S_IFSOCK
    }
}

/// Whether `stream` is one end of an open Unix pair, whose ends have no address.
fn is_unnamed_pair(stream: RawFd) -> bool {
    // SAFETY: `sockaddr_un` is plain data, and getpeername writes at most
    // `length` bytes of it.
    unsafe {
        let mut address: libc::sockaddr_un = std::mem::zeroed();
        let mut length = size_of::<libc::sockaddr_un>() as libc::socklen_t;
        libc::getpeername(stream, (&raw mut address).cast(), &mut length) == 0
            && i32::from(address.sun_family) == libc::AF_UNIX
            && address.sun_path.iter().all(|byte| *byte == 0)
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::net::{UnixListener, UnixStream};

    use super::*;

    #[test]
    fn a_connection_is_dropped_and_a_file_or_an_unnamed_pair_stays() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("s");
        let listener = UnixListener::bind(&path).unwrap();
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let (end, _other) = UnixStream::pair().unwrap();
        let file = File::create(root.path().join("log")).unwrap();
        let streams: [(&str, OwnedFd, bool); 5] = [
            (
                "to a path",
                UnixStream::connect(&path).unwrap().into(),
                false,
            ),
            (
                "over TCP",
                TcpStream::connect(tcp.local_addr().unwrap())
                    .unwrap()
                    .into(),
                false,
            ),
            ("a listener", listener.into(), false),
            ("an unnamed pair", end.into(), true),
            ("a file", file.into(), true),
        ];
        for (case, stream, stays) in streams {
            let was_socket = is_socket(stream.as_raw_fd());
            drop_socket(stream.as_raw_fd()).unwrap();
            assert_eq!(is_socket(stream.as_raw_fd()), was_socket && stays, "{case}");
            // It is open either way.
            File::from(stream).metadata().unwrap();
        }
    }
}
