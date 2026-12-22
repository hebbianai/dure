use super::{
    KernelPeerCredential, LocalUserIdentity, PeerIdentityError, PeerIdentitySource,
    verify_same_user,
};
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, RawFd};
use std::os::unix::net::UnixStream;

pub struct UnixSocketPeerIdentity<'a> {
    socket: &'a UnixStream,
}

impl<'a> UnixSocketPeerIdentity<'a> {
    #[must_use]
    pub fn new(socket: &'a UnixStream) -> Self {
        Self { socket }
    }
}

impl PeerIdentitySource for UnixSocketPeerIdentity<'_> {
    fn peer_identity(&self) -> Result<LocalUserIdentity, PeerIdentityError> {
        peer_identity_for_socket(self.socket)
    }
}

#[must_use]
pub fn current_user_identity() -> LocalUserIdentity {
    // SAFETY: geteuid has no arguments and does not dereference memory.
    LocalUserIdentity::UnixUid(unsafe { libc::geteuid() })
}

pub fn peer_identity_for_socket(
    socket: &UnixStream,
) -> Result<LocalUserIdentity, PeerIdentityError> {
    platform_peer_identity(socket.as_raw_fd())
}

/// Verifies that the socket's peer is this euid **and** that the socket is a
/// pathname socket, returning the only evidence that authorizes a
/// colocation-dependent operation.
///
/// The pathname requirement is what makes the answer mean anything. Both
/// endpoints of a `socketpair(2)` report the calling process's own uid, so a
/// bare same-user check passes on a transport that proves nothing about who is
/// on the other end — see `socket_pair_is_refused_because_it_proves_nothing`.
///
/// A pathname is present in exactly one direction, and which one depends on
/// how the socket was obtained. Measured on darwin 25.4.0 against a bound
/// `AF_UNIX` listener:
///
/// | | `getsockname` | `getpeername` |
/// |---|---|---|
/// | dialed (client) | empty | path |
/// | accepted (server) | path | empty |
/// | `socketpair` | empty | empty |
///
/// So the test is "a pathname in *either* direction". Checking only
/// `getsockname` would refuse every dialed socket — which is every socket the
/// Hmux client owns, since it connects and never binds.
///
/// Linux abstract-namespace sockets (leading NUL, name in the remaining bytes)
/// are refused. Hmux addresses are filesystem paths under a `path_security`
/// managed directory, so refusing the abstract namespace is the conservative
/// and correct answer here.
pub fn verify_pathname_socket_same_user(
    socket: &UnixStream,
) -> Result<KernelPeerCredential, PeerIdentityError> {
    let fd = socket.as_raw_fd();
    if !address_has_pathname(fd, AddressSide::Local)?
        && !address_has_pathname(fd, AddressSide::Peer)?
    {
        return Err(PeerIdentityError::NotAPathnameSocket);
    }
    let verified = verify_same_user(
        &UnixSocketPeerIdentity::new(socket),
        &current_user_identity(),
    )?;
    Ok(KernelPeerCredential::from_kernel(verified))
}

/// Verifies what [`verify_pathname_socket_same_user`] does, and that the
/// kernel names `listener_process_id` as the process serving the dialed path.
///
/// A same-user pathname socket proves where its *listener* runs, and only
/// that. Any process of this user that can replace a socket file can answer at
/// its path, so an operation that signals a recorded process on the strength
/// of a dial must also know the listener is that process. The kernel records
/// the listener when it binds and listens, before it accepts or replies, so a
/// stuck process still answers this.
pub fn verify_pathname_socket_listener(
    socket: &UnixStream,
    listener_process_id: u32,
) -> Result<KernelPeerCredential, PeerIdentityError> {
    let credential = verify_pathname_socket_same_user(socket)?;
    let actual = platform_peer_process_id(socket.as_raw_fd())?;
    if actual != listener_process_id {
        return Err(PeerIdentityError::PeerProcessMismatch {
            expected: listener_process_id,
            actual,
        });
    }
    Ok(credential)
}

/// The process at the other end of a pathname socket, when it is this
/// user's: the one that dialed a socket this process accepted, or the
/// listener of one it dialed. The kernel records it at `connect(2)`. On macOS
/// it is the socket's own process (`LOCAL_PEERPID`), never the effective one
/// another process can lend it (`LOCAL_PEEREPID`). Takes the descriptor so a
/// stream of any runtime can ask.
pub fn socket_peer_process(socket: BorrowedFd<'_>) -> Result<u32, PeerIdentityError> {
    let fd = socket.as_raw_fd();
    verify_same_user_pathname(fd)?;
    platform_peer_process_id(fd)
}

/// The audit token of the process at the other end of a pathname socket of
/// this user's (`LOCAL_PEERTOKEN`). It names that one process: its pid, and
/// which use of that pid it is, so a check of its code signature is a check
/// of that process and of no later one that has its pid.
#[cfg(target_os = "macos")]
pub fn socket_peer_audit_token(socket: BorrowedFd<'_>) -> Result<[u32; 8], PeerIdentityError> {
    let fd = socket.as_raw_fd();
    verify_same_user_pathname(fd)?;
    let mut token = [0_u32; 8];
    let mut length = libc::socklen_t::try_from(std::mem::size_of_val(&token))
        .expect("audit token size fits socklen_t");
    // SAFETY: token points to writable storage of the advertised size, length
    // is initialized, and fd is borrowed from a live socket.
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERTOKEN,
            token.as_mut_ptr().cast(),
            &mut length,
        )
    };
    if result != 0 {
        return Err(PeerIdentityError::Os {
            operation: "LOCAL_PEERTOKEN",
            source: io::Error::last_os_error(),
        });
    }
    if usize::try_from(length).ok() != Some(std::mem::size_of_val(&token)) {
        return Err(PeerIdentityError::InvalidKernelResponse {
            operation: "LOCAL_PEERTOKEN",
        });
    }
    Ok(token)
}

/// A pidfd of the process at the other end of a pathname socket of this
/// user's (`SO_PEERPIDFD`, Linux 6.5 and later): the process the kernel
/// recorded at `connect(2)`, the listener of a dialed socket. Unlike its pid,
/// it never comes to name another process: see [`pidfd_process_id`]. An
/// older kernel refuses with `ENOPROTOOPT`.
#[cfg(target_os = "linux")]
pub fn socket_peer_pidfd(
    socket: BorrowedFd<'_>,
) -> Result<std::os::fd::OwnedFd, PeerIdentityError> {
    use std::os::fd::FromRawFd as _;
    let fd = socket.as_raw_fd();
    verify_same_user_pathname(fd)?;
    let mut pidfd: libc::c_int = -1;
    let mut length = libc::socklen_t::try_from(std::mem::size_of_val(&pidfd))
        .expect("an int's size fits socklen_t");
    // SAFETY: pidfd points to writable storage of the advertised size, length
    // is initialized, and fd is borrowed from a live socket.
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERPIDFD,
            std::ptr::addr_of_mut!(pidfd).cast(),
            &mut length,
        )
    };
    if result != 0 {
        return Err(PeerIdentityError::Os {
            operation: "SO_PEERPIDFD",
            source: io::Error::last_os_error(),
        });
    }
    if usize::try_from(length).ok() != Some(std::mem::size_of_val(&pidfd)) || pidfd < 0 {
        return Err(PeerIdentityError::InvalidKernelResponse {
            operation: "SO_PEERPIDFD",
        });
    }
    // SAFETY: the kernel created this descriptor for this call, close-on-exec
    // as every pidfd is, and nothing else owns it.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(pidfd) })
}

/// The pid, as this process sees pids, of the process `pidfd` refers to
/// while it runs; none once it has ended, when the kernel reads it as -1.
#[cfg(target_os = "linux")]
#[must_use]
pub fn pidfd_process_id(pidfd: BorrowedFd<'_>) -> Option<u32> {
    let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", pidfd.as_raw_fd())).ok()?;
    let pid = info.lines().find_map(|line| line.strip_prefix("Pid:"))?;
    pid.trim().parse::<u32>().ok().filter(|pid| *pid > 0)
}

/// That `fd` is a pathname socket whose other end is this user's.
fn verify_same_user_pathname(fd: RawFd) -> Result<(), PeerIdentityError> {
    if !address_has_pathname(fd, AddressSide::Local)?
        && !address_has_pathname(fd, AddressSide::Peer)?
    {
        return Err(PeerIdentityError::NotAPathnameSocket);
    }
    verify_same_user(&|| platform_peer_identity(fd), &current_user_identity())?;
    Ok(())
}

#[derive(Clone, Copy)]
enum AddressSide {
    Local,
    Peer,
}

impl AddressSide {
    fn operation(self) -> &'static str {
        match self {
            Self::Local => "getsockname",
            Self::Peer => "getpeername",
        }
    }
}

fn address_has_pathname(fd: RawFd, side: AddressSide) -> Result<bool, PeerIdentityError> {
    // SAFETY: sockaddr_un is a plain-old-data C struct; an all-zero bit
    // pattern is a valid (empty) value for every field.
    let mut address = unsafe { std::mem::zeroed::<libc::sockaddr_un>() };
    let mut length = libc::socklen_t::try_from(std::mem::size_of::<libc::sockaddr_un>())
        .expect("sockaddr_un size fits socklen_t");
    // SAFETY: address points to writable storage of the advertised size,
    // length is initialized, and fd is borrowed from a live UnixStream.
    let result = unsafe {
        let storage = std::ptr::addr_of_mut!(address).cast::<libc::sockaddr>();
        match side {
            AddressSide::Local => libc::getsockname(fd, storage, &mut length),
            AddressSide::Peer => libc::getpeername(fd, storage, &mut length),
        }
    };
    if result != 0 {
        let error = io::Error::last_os_error();
        // An unconnected endpoint has no peer name. That is not an OS failure
        // to report, it is the absence of a pathname.
        if side_reports_missing_name(&error) {
            return Ok(false);
        }
        return Err(PeerIdentityError::Os {
            operation: side.operation(),
            source: error,
        });
    }
    let path_offset =
        std::mem::size_of::<libc::sockaddr_un>() - std::mem::size_of_val(&address.sun_path);
    if usize::try_from(length).unwrap_or(0) <= path_offset {
        return Ok(false);
    }
    Ok(address.sun_path[0] != 0)
}

fn side_reports_missing_name(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENOTCONN) | Some(libc::EINVAL)
    )
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer_credentials(fd: RawFd) -> Result<libc::ucred, PeerIdentityError> {
    let mut credentials = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut length = libc::socklen_t::try_from(std::mem::size_of::<libc::ucred>())
        .expect("ucred size fits socklen_t");
    // SAFETY: credentials points to writable storage of the advertised size,
    // length is initialized, and fd is borrowed from a live UnixStream.
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            credentials.as_mut_ptr().cast(),
            &mut length,
        )
    };
    if result != 0 {
        return Err(PeerIdentityError::Os {
            operation: "SO_PEERCRED",
            source: io::Error::last_os_error(),
        });
    }
    if usize::try_from(length).ok() != Some(std::mem::size_of::<libc::ucred>()) {
        return Err(PeerIdentityError::InvalidKernelResponse {
            operation: "SO_PEERCRED",
        });
    }
    // SAFETY: getsockopt succeeded and reported a complete ucred value.
    Ok(unsafe { credentials.assume_init() })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn platform_peer_identity(fd: RawFd) -> Result<LocalUserIdentity, PeerIdentityError> {
    Ok(LocalUserIdentity::UnixUid(peer_credentials(fd)?.uid))
}

/// Linux records the listener's credentials at `listen(2)` and copies them to
/// every socket that connects to it.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn platform_peer_process_id(fd: RawFd) -> Result<u32, PeerIdentityError> {
    positive_process_id(peer_credentials(fd)?.pid, "SO_PEERCRED")
}

/// A connection to a listener is the socket XNU creates from it, which
/// inherits the listener's last owner whether or not it was accepted.
#[cfg(target_os = "macos")]
fn platform_peer_process_id(fd: RawFd) -> Result<u32, PeerIdentityError> {
    let mut process_id: libc::pid_t = 0;
    let mut length = libc::socklen_t::try_from(std::mem::size_of::<libc::pid_t>())
        .expect("pid_t size fits socklen_t");
    // SAFETY: process_id points to writable storage of the advertised size,
    // length is initialized, and fd is borrowed from a live UnixStream.
    let result = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            std::ptr::addr_of_mut!(process_id).cast(),
            &mut length,
        )
    };
    if result != 0 {
        return Err(PeerIdentityError::Os {
            operation: "LOCAL_PEERPID",
            source: io::Error::last_os_error(),
        });
    }
    if usize::try_from(length).ok() != Some(std::mem::size_of::<libc::pid_t>()) {
        return Err(PeerIdentityError::InvalidKernelResponse {
            operation: "LOCAL_PEERPID",
        });
    }
    positive_process_id(process_id, "LOCAL_PEERPID")
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
fn platform_peer_process_id(_fd: RawFd) -> Result<u32, PeerIdentityError> {
    Err(PeerIdentityError::Unsupported {
        capability: super::UnsupportedPeerIdentityCapability::KernelSocketPeerProcess,
        platform: std::env::consts::OS,
    })
}

#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
fn positive_process_id(
    process_id: libc::pid_t,
    operation: &'static str,
) -> Result<u32, PeerIdentityError> {
    u32::try_from(process_id)
        .ok()
        .filter(|process_id| *process_id != 0)
        .ok_or(PeerIdentityError::InvalidKernelResponse { operation })
}

#[cfg(any(
    target_os = "macos",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
fn platform_peer_identity(fd: RawFd) -> Result<LocalUserIdentity, PeerIdentityError> {
    let mut user_id = libc::uid_t::MAX;
    let mut group_id = libc::gid_t::MAX;
    // SAFETY: both output pointers are valid and fd is borrowed from a live
    // UnixStream. getpeereid initializes both values on success.
    let result = unsafe { libc::getpeereid(fd, &mut user_id, &mut group_id) };
    if result != 0 {
        return Err(PeerIdentityError::Os {
            operation: "getpeereid",
            source: io::Error::last_os_error(),
        });
    }
    Ok(LocalUserIdentity::UnixUid(user_id))
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
)))]
fn platform_peer_identity(_fd: RawFd) -> Result<LocalUserIdentity, PeerIdentityError> {
    Err(PeerIdentityError::Unsupported {
        capability: super::UnsupportedPeerIdentityCapability::KernelSocketCredentials,
        platform: std::env::consts::OS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_socket_pair_reports_same_process_user() {
        let (left, right) = UnixStream::pair().unwrap();

        assert_eq!(
            peer_identity_for_socket(&left).unwrap(),
            current_user_identity()
        );
        assert_eq!(
            peer_identity_for_socket(&right).unwrap(),
            current_user_identity()
        );
    }

    /// The reason `verify_pathname_socket_same_user` exists. A socketpair
    /// satisfies every same-user check while proving nothing about who is on
    /// the other end, so a relay carried over one would mint a colocation
    /// witness it did not earn.
    #[test]
    fn socket_pair_is_refused_because_it_proves_nothing() {
        let (left, right) = UnixStream::pair().unwrap();

        for socket in [&left, &right] {
            assert!(matches!(
                verify_pathname_socket_same_user(socket),
                Err(PeerIdentityError::NotAPathnameSocket)
            ));
        }
    }

    /// Both ends of a real pathname socket must pass — the accepted side
    /// carries the path in `getsockname`, the dialed side in `getpeername`.
    /// A `getsockname`-only rule would refuse every client attach.
    #[test]
    fn pathname_socket_is_accepted_from_both_directions() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("peer-identity.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();

        let dialed = UnixStream::connect(&path).unwrap();
        let (accepted, _) = listener.accept().unwrap();

        let dialed_credential = verify_pathname_socket_same_user(&dialed).unwrap();
        let accepted_credential = verify_pathname_socket_same_user(&accepted).unwrap();

        assert_eq!(dialed_credential.identity(), &current_user_identity());
        assert_eq!(accepted_credential.identity(), &current_user_identity());
    }

    const LISTENER_FIXTURE_PATH_ENV: &str = "HMUX_TEST_PEER_LISTENER_PATH";

    /// Listens without ever accepting, like a Host that cannot reply.
    #[test]
    #[ignore = "launched as a separate listener process by a_dialed_socket_names_its_listener_process"]
    fn listener_process_fixture() {
        let Some(path) = std::env::var_os(LISTENER_FIXTURE_PATH_ENV) else {
            return;
        };
        let _listener = std::os::unix::net::UnixListener::bind(path).unwrap();
        loop {
            std::thread::park();
        }
    }

    /// A child this test spawned; dropping it kills and reaps that exact pid.
    struct OwnedChild(std::process::Child);

    impl Drop for OwnedChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn connect_when_listening(path: &std::path::Path) -> UnixStream {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match UnixStream::connect(path) {
                Ok(stream) => return stream,
                Err(error)
                    if std::time::Instant::now() < deadline
                        && matches!(
                            error.kind(),
                            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                        ) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => panic!("the listener fixture never listened: {error}"),
            }
        }
    }

    /// The kernel names the listening process, not the dialer, before the
    /// listener accepts or replies.
    #[test]
    fn a_dialed_socket_names_its_listener_process() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("listener.sock");
        let listener = OwnedChild(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "local_peer_identity::unix::tests::listener_process_fixture",
                    "--ignored",
                ])
                .env(LISTENER_FIXTURE_PATH_ENV, &path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        let dialed = connect_when_listening(&path);
        let listener_process_id = listener.0.id();

        let credential = verify_pathname_socket_listener(&dialed, listener_process_id).unwrap();
        let dialer = verify_pathname_socket_listener(&dialed, std::process::id());

        assert_eq!(credential.identity(), &current_user_identity());
        {
            use std::os::fd::AsFd as _;
            assert_eq!(
                socket_peer_process(dialed.as_fd()).unwrap(),
                listener_process_id
            );
            #[cfg(target_os = "linux")]
            assert_eq!(
                pidfd_process_id(socket_peer_pidfd(dialed.as_fd()).unwrap().as_fd()),
                Some(listener_process_id)
            );
            // The token's sixth word is the pid it names (`audit_token_to_pid`).
            #[cfg(target_os = "macos")]
            assert_eq!(
                socket_peer_audit_token(dialed.as_fd()).unwrap()[5],
                listener_process_id
            );
        }
        assert!(matches!(
            dialer,
            Err(PeerIdentityError::PeerProcessMismatch { expected, actual })
                if expected == std::process::id() && actual == listener_process_id
        ));
    }

    const DIALER_FIXTURE_PATH_ENV: &str = "HMUX_TEST_PEER_DIALER_PATH";

    /// Dials once and stays, like a client that waits for its answer.
    #[test]
    #[ignore = "launched as a separate dialing process by an_accepted_socket_names_the_process_that_dialed"]
    fn dialer_process_fixture() {
        let Some(path) = std::env::var_os(DIALER_FIXTURE_PATH_ENV) else {
            return;
        };
        let _dialed = connect_when_listening(std::path::Path::new(&path));
        loop {
            std::thread::park();
        }
    }

    /// A server hears which process dialed it, not its own.
    #[test]
    fn an_accepted_socket_names_the_process_that_dialed() {
        use std::os::fd::AsFd as _;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("server.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let dialer = OwnedChild(
            std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "local_peer_identity::unix::tests::dialer_process_fixture",
                    "--ignored",
                ])
                .env(DIALER_FIXTURE_PATH_ENV, &path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap(),
        );
        let (accepted, _) = listener.accept().unwrap();

        let peer = socket_peer_process(accepted.as_fd()).unwrap();

        assert_eq!(peer, dialer.0.id());
        assert_ne!(peer, std::process::id());
        let (left, _right) = UnixStream::pair().unwrap();
        assert!(matches!(
            socket_peer_process(left.as_fd()),
            Err(PeerIdentityError::NotAPathnameSocket)
        ));
        // Its pidfd names it while it runs, and no process once it has ended,
        // whichever one gets its pid next.
        #[cfg(target_os = "linux")]
        {
            let pidfd = socket_peer_pidfd(accepted.as_fd()).unwrap();
            assert_eq!(pidfd_process_id(pidfd.as_fd()), Some(peer));
            let mut dialer = dialer;
            let _ = dialer.0.kill();
            dialer.0.wait().unwrap();
            assert_eq!(pidfd_process_id(pidfd.as_fd()), None);
        }
    }

    #[test]
    fn a_socket_pair_names_no_listener() {
        let (left, _right) = UnixStream::pair().unwrap();

        assert!(matches!(
            verify_pathname_socket_listener(&left, std::process::id()),
            Err(PeerIdentityError::NotAPathnameSocket)
        ));
    }
}
