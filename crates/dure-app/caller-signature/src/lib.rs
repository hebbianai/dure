//! Whether the process at the other end of a local socket is a signed
//! release of Dure, and whether this process is one (#1799).
//!
//! Every process that may connect to the backend runs as its one user, so
//! the socket alone can't tell the app from an agent. On macOS the kernel
//! names a socket's peer by an audit token, and the system checks the code
//! of the process that token names against a requirement: this team's
//! Developer ID and the program's identifier.
//!
//! The kernel builds that token when it is asked, from whichever process
//! used the peer's socket last, as that process is then. A process could
//! send a request and then replace itself with the signed app: the same pid,
//! started suspended so that the app's own code never runs. So a caller is
//! checked by a handshake on one connection ([`PeerHandshake`]): it asks
//! for a challenge, then sends its request with it. The token is read right
//! after each, and both must name the same process image, with the same pid
//! and pid version (every exec changes the version). Only then is that
//! image's code checked. A process that becomes the app after the challenge
//! has another version. One that became the app before it can't read the
//! challenge or write the request, and another process that does has
//! another token.
//!
//! This stops a process from passing as the app through the backend's
//! socket. It doesn't stop code running as the same user from writing
//! Dure's own files, the backend's store among them; nothing inside Dure
//! can.
//!
//! Off macOS nothing is verified: no peer passes, and this process is never
//! a signed release.

use std::os::fd::RawFd;

/// The team that signs Dure's releases, as the app's keystore requirement
/// names it.
pub const TEAM: &str = "8L5WFHS4F9";
/// The release app's identifier.
pub const APP_IDENTIFIER: &str = "io.hebbian.ade";

/// The code requirement that a release of the Dure program `identifier`
/// meets: a Developer ID of this team, with that identifier.
#[must_use]
pub fn release_requirement(identifier: &str) -> String {
    format!(
        "identifier \"{identifier}\" and anchor apple generic \
        and certificate 1[field.1.2.840.113635.100.6.2.6] \
        and certificate leaf[field.1.2.840.113635.100.6.1.13] \
        and certificate leaf[subject.OU] = \"{TEAM}\""
    )
}

/// How this running process is signed, as the kernel holds it: what was
/// loaded, not what the file on disk is now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OwnSigning {
    /// Signed by this team: a release.
    Release,
    /// Signed by nobody or by another team, or a platform without code
    /// signing.
    NotRelease,
    /// The kernel didn't say. Treat it as neither.
    Unknown,
}

/// A challenge, then the request that answers it, on one connection. Keep
/// one per connection.
#[derive(Debug, Default)]
pub struct PeerHandshake {
    pending: Option<Pending>,
}

#[derive(Debug)]
struct Pending {
    challenge: String,
    token: Option<AuditToken>,
}

/// `audit_token_t`: eight 32-bit words.
type AuditToken = [u8; 32];

impl PeerHandshake {
    /// A new challenge for the peer of `socket`, whose token is read now.
    /// A newer challenge replaces the one before. `None` when no randomness
    /// was available.
    pub fn challenge(&mut self, socket: RawFd) -> Option<String> {
        self.pending = None;
        let token = peer_token(socket);
        let challenge = random_hex()?;
        self.pending = Some(Pending {
            challenge: challenge.clone(),
            token,
        });
        Some(challenge)
    }

    /// Whether the request just read from `socket`, which carried
    /// `answer`, comes from the process image that took this connection's
    /// challenge, and whether that image meets `requirement`. A challenge
    /// is answered once.
    pub fn answered_by(&mut self, socket: RawFd, answer: Option<&str>, requirement: &str) -> bool {
        let now = peer_token(socket);
        let Some(pending) = self.pending.take() else {
            return false;
        };
        answer == Some(pending.challenge.as_str())
            && pending.token.is_some()
            && pending.token == now
            && now.is_some_and(|token| satisfies(&token, requirement))
    }
}

fn random_hex() -> Option<String> {
    use std::fmt::Write as _;
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    let mut value = String::with_capacity(32);
    for byte in bytes {
        let _ = write!(value, "{byte:02x}");
    }
    Some(value)
}

#[cfg(not(target_os = "macos"))]
fn peer_token(_socket: RawFd) -> Option<AuditToken> {
    None
}

#[cfg(not(target_os = "macos"))]
fn satisfies(_token: &AuditToken, _requirement: &str) -> bool {
    false
}

#[cfg(not(target_os = "macos"))]
#[must_use]
pub fn own_signing() -> OwnSigning {
    OwnSigning::NotRelease
}

#[cfg(target_os = "macos")]
pub use macos::own_signing;
#[cfg(target_os = "macos")]
use macos::{peer_token, satisfies};

#[cfg(target_os = "macos")]
mod macos {
    use std::os::fd::RawFd;
    use std::str::FromStr;

    use core_foundation::base::TCFType;
    use core_foundation::data::CFData;
    use security_framework::os::macos::code_signing::{
        Flags, GuestAttributes, SecCode, SecRequirement,
    };

    use super::{AuditToken, OwnSigning, TEAM};

    pub(super) fn peer_token(socket: RawFd) -> Option<AuditToken> {
        let mut token: AuditToken = [0; 32];
        let mut length = token.len() as libc::socklen_t;
        // SAFETY: `token` is a writable buffer of `length` bytes, and the
        // kernel writes at most that many.
        let status = unsafe {
            libc::getsockopt(
                socket,
                libc::SOL_LOCAL,
                libc::LOCAL_PEERTOKEN,
                token.as_mut_ptr().cast(),
                &mut length,
            )
        };
        (status == 0 && length as usize == token.len()).then_some(token)
    }

    /// Whether the process image `token` names meets `requirement`. A token
    /// whose process has since exited or exec'd names no code.
    pub(super) fn satisfies(token: &AuditToken, requirement: &str) -> bool {
        let Ok(requirement) = SecRequirement::from_str(requirement) else {
            return false;
        };
        let token = CFData::from_buffer(token);
        let mut attributes = GuestAttributes::new();
        attributes.set_audit_token(token.as_concrete_TypeRef());
        SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE)
            .and_then(|code| code.check_validity(Flags::NONE, &requirement))
            .is_ok()
    }

    unsafe extern "C" {
        /// `<sys/codesign.h>`: the kernel's code-signing facts of a process.
        fn csops(
            pid: libc::pid_t,
            ops: libc::c_uint,
            useraddr: *mut libc::c_void,
            usersize: libc::size_t,
        ) -> libc::c_int;
    }

    const CS_OPS_TEAMID: libc::c_uint = 14;

    /// The team the kernel recorded for this process when it loaded it.
    /// A process with no team (ad hoc or linker signed) is no release; one
    /// the kernel can't answer for, such as an unsigned process, is
    /// unknown.
    #[must_use]
    pub fn own_signing() -> OwnSigning {
        // An eight-byte blob header, then the team as a C string.
        let mut blob = [0_u8; 8 + 64];
        // SAFETY: `blob` is a writable buffer of `blob.len()` bytes, and the
        // kernel writes at most that many.
        let status = unsafe {
            csops(
                libc::getpid(),
                CS_OPS_TEAMID,
                blob.as_mut_ptr().cast(),
                blob.len(),
            )
        };
        if status != 0 {
            return match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ENOENT) => OwnSigning::NotRelease,
                _ => OwnSigning::Unknown,
            };
        }
        let team = &blob[8..];
        let Some(end) = team.iter().position(|byte| *byte == 0) else {
            return OwnSigning::Unknown;
        };
        match std::str::from_utf8(&team[..end]) {
            Ok(TEAM) => OwnSigning::Release,
            Ok(_) => OwnSigning::NotRelease,
            Err(_) => OwnSigning::Unknown,
        }
    }
}

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;

    use super::*;

    #[test]
    fn off_macos_nothing_is_verified() {
        assert_eq!(own_signing(), OwnSigning::NotRelease);
        let (server, _client) = UnixStream::pair().unwrap();
        let mut handshake = PeerHandshake::default();
        let challenge = handshake.challenge(server.as_raw_fd()).unwrap();
        assert_eq!(challenge.len(), 32);
        assert!(!handshake.answered_by(server.as_raw_fd(), Some(&challenge), "always"));
    }
}

/// On macOS, with real processes: Apple's own `nc` and `true` stand in for
/// a signed program, since no test can hold the release app's signature.
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::ffi::CString;
    use std::io::{BufRead, BufReader, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
    use std::time::{Duration, Instant};

    use super::*;

    const NC: &str = "identifier \"com.apple.nc\" and anchor apple";
    const TRUE: &str = "identifier \"com.apple.true\" and anchor apple";
    const PEER_ROLE: &str = "DURE_CALLER_SIGNATURE_PEER_ROLE";

    /// A child process this test started, stopped by its own pid.
    struct Peer(Child);

    impl Drop for Peer {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn line(reader: &mut impl BufRead) -> String {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        line.trim_end().to_owned()
    }

    fn send(mut socket: &UnixStream, text: &str) {
        socket.write_all(format!("{text}\n").as_bytes()).unwrap();
    }

    /// Whether the peer, as the kernel names it now, meets `requirement`:
    /// the one check a single request had before the handshake.
    fn peer_now_meets(socket: &UnixStream, requirement: &str) -> bool {
        peer_token(socket.as_raw_fd()).is_some_and(|token| satisfies(&token, requirement))
    }

    #[test]
    fn a_challenge_passes_only_when_its_own_peer_answers_it_once() {
        let (server, client) = UnixStream::pair().unwrap();
        let fd = server.as_raw_fd();
        let mut handshake = PeerHandshake::default();
        // `always` is met by any code, so only the handshake decides here.
        send(&client, "challenge");
        let challenge = handshake.challenge(fd).unwrap();
        assert!(!handshake.answered_by(fd, Some(&"0".repeat(32)), "always"));
        // A wrong answer used the challenge up.
        assert!(!handshake.answered_by(fd, Some(&challenge), "always"));
        let challenge = handshake.challenge(fd).unwrap();
        assert!(!handshake.answered_by(fd, None, "always"));
        let challenge_again = handshake.challenge(fd).unwrap();
        assert_ne!(challenge, challenge_again);
        assert!(handshake.answered_by(fd, Some(&challenge_again), "always"));
        assert!(!handshake.answered_by(fd, Some(&challenge_again), "always"));
    }

    #[test]
    fn an_unsigned_peer_is_not_the_app() {
        // This test binary is linker signed, by no team.
        let (server, client) = UnixStream::pair().unwrap();
        let fd = server.as_raw_fd();
        let mut handshake = PeerHandshake::default();
        let challenge = handshake.challenge(fd).unwrap();
        send(&client, &format!("put {challenge}"));
        let app = release_requirement(APP_IDENTIFIER);
        assert!(!handshake.answered_by(fd, Some(&challenge), &app));
        assert_ne!(own_signing(), OwnSigning::Release);
    }

    /// One round of the handshake through `nc`, which relays what this test
    /// writes to its input onto the socket, and the socket to its output.
    fn round_through_nc(
        handshake: &mut PeerHandshake,
        server: &UnixStream,
        input: &mut ChildStdin,
        output: &mut BufReader<ChildStdout>,
        requirement: &str,
    ) -> bool {
        let mut reader = BufReader::new(server);
        input.write_all(b"challenge\n").unwrap();
        assert_eq!(line(&mut reader), "challenge");
        let challenge = handshake.challenge(server.as_raw_fd()).unwrap();
        send(server, &challenge);
        assert_eq!(line(output), challenge);
        input
            .write_all(format!("put {challenge}\n").as_bytes())
            .unwrap();
        assert_eq!(line(&mut reader), format!("put {challenge}"));
        handshake.answered_by(server.as_raw_fd(), Some(&challenge), requirement)
    }

    #[test]
    fn a_signed_peer_that_is_not_the_app_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("backend.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let mut nc = Peer(
            Command::new("/usr/bin/nc")
                .arg("-U")
                .arg(&path)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let (server, _) = listener.accept().unwrap();
        let mut input = nc.0.stdin.take().unwrap();
        let mut output = BufReader::new(nc.0.stdout.take().unwrap());
        let mut handshake = PeerHandshake::default();
        let app = release_requirement(APP_IDENTIFIER);
        assert!(!round_through_nc(
            &mut handshake,
            &server,
            &mut input,
            &mut output,
            &app
        ));
        // The same signed peer does pass a requirement it meets: what refused
        // it above was the requirement, not the handshake.
        assert!(round_through_nc(
            &mut handshake,
            &server,
            &mut input,
            &mut output,
            NC
        ));
    }

    /// Starts this test binary again as the peer `role`, with `socket` as
    /// its standard input.
    fn start_peer(role: &str, socket: UnixStream) -> Peer {
        Peer(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "tests::peer_role",
                    "--exact",
                    "--ignored",
                    "--test-threads=1",
                ])
                .env(PEER_ROLE, role)
                .stdin(Stdio::from(OwnedFd::from(socket)))
                .stdout(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }

    /// Waits until the peer runs `program`: it has replaced itself.
    fn wait_for_image(peer: &mut Peer, program: &str) {
        let deadline = Instant::now() + Duration::from_secs(20);
        let pid = peer.0.id() as libc::c_int;
        loop {
            assert!(peer.0.try_wait().unwrap().is_none(), "the peer exited");
            let mut path = [0_u8; 4096];
            // SAFETY: `path` is a writable buffer of its length.
            let length =
                unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
            if length > 0 && &path[..length as usize] == program.as_bytes() {
                return;
            }
            assert!(Instant::now() < deadline, "the peer never became {program}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A process asks for the challenge and sends the request as itself,
    /// then replaces itself with a signed program, started suspended, before
    /// the backend reads its token (here the backend just waits; an attacker
    /// would stop it). The kernel now names the signed program at that pid,
    /// so a single check passes; the handshake doesn't.
    #[test]
    fn a_peer_that_becomes_a_signed_program_after_its_request_is_refused() {
        let (server, client) = UnixStream::pair().unwrap();
        let fd = server.as_raw_fd();
        let mut peer = start_peer("after_request", client);
        let mut reader = BufReader::new(&server);
        let mut handshake = PeerHandshake::default();
        assert_eq!(line(&mut reader), "challenge");
        let challenge = handshake.challenge(fd).unwrap();
        send(&server, &challenge);
        assert_eq!(line(&mut reader), format!("put {challenge}"));
        wait_for_image(&mut peer, "/usr/bin/true");
        assert!(peer_now_meets(&server, TRUE));
        assert!(!handshake.answered_by(fd, Some(&challenge), TRUE));
    }

    /// A process asks for the challenge, then becomes the signed program
    /// before the backend reads its token, so the challenge is the signed
    /// program's. It can't answer it, suspended; another process that reads
    /// and answers it has another token.
    #[test]
    fn a_peer_that_became_a_signed_program_before_the_challenge_cannot_answer_it() {
        let (server, client) = UnixStream::pair().unwrap();
        let fd = server.as_raw_fd();
        let mut peer = start_peer("before_challenge", client.try_clone().unwrap());
        let mut reader = BufReader::new(&server);
        let mut handshake = PeerHandshake::default();
        assert_eq!(line(&mut reader), "challenge");
        wait_for_image(&mut peer, "/usr/bin/true");
        let challenge = handshake.challenge(fd).unwrap();
        assert!(peer_now_meets(&server, TRUE));
        send(&server, &challenge);
        // This process answers, through its own copy of the peer's socket.
        assert_eq!(line(&mut BufReader::new(&client)), challenge);
        send(&client, &format!("put {challenge}"));
        assert_eq!(line(&mut reader), format!("put {challenge}"));
        assert!(!handshake.answered_by(fd, Some(&challenge), TRUE));
    }

    /// The peer the two tests above start: it writes its requests on its
    /// standard input, a socket, then becomes `/usr/bin/true`, suspended.
    #[test]
    #[ignore = "the peer process that the exec tests start"]
    fn peer_role() {
        let Ok(role) = std::env::var(PEER_ROLE) else {
            return;
        };
        // SAFETY: the test that started this process made its standard input
        // its end of the socket, and nothing else here uses it.
        let socket = unsafe { UnixStream::from(OwnedFd::from_raw_fd(0)) };
        send(&socket, "challenge");
        if role == "after_request" {
            let challenge = line(&mut BufReader::new(&socket));
            send(&socket, &format!("put {challenge}"));
        }
        become_suspended("/usr/bin/true");
    }

    fn become_suspended(program: &str) -> ! {
        let program = CString::new(program).unwrap();
        let argv = [program.as_ptr().cast_mut(), std::ptr::null_mut()];
        let envp = [std::ptr::null_mut()];
        // SAFETY: the attributes are initialised before use, and the program,
        // arguments and environment are NUL-terminated and outlive the call,
        // which on success never returns.
        let status = unsafe {
            let mut attributes: libc::posix_spawnattr_t = std::ptr::null_mut();
            assert_eq!(libc::posix_spawnattr_init(&mut attributes), 0);
            let flags = libc::POSIX_SPAWN_SETEXEC | libc::POSIX_SPAWN_START_SUSPENDED;
            assert_eq!(
                libc::posix_spawnattr_setflags(&mut attributes, flags as libc::c_short),
                0
            );
            let mut pid = 0;
            libc::posix_spawn(
                &mut pid,
                program.as_ptr(),
                std::ptr::null(),
                &attributes,
                argv.as_ptr(),
                envp.as_ptr(),
            )
        };
        panic!("posix_spawn returned {status}");
    }
}
