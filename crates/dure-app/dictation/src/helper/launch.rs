use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use dure_code_signature::AuditToken;
use hmux_local_platform::local_peer_identity::socket_peer_audit_token;

use super::handover::Counter;
use super::wire::Key;
use super::{copy::placed, recording::follow};
use crate::{AudioSource, DictationError, Recording, Stop};

/// A helper that has not connected by now will not.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The helper of a release, or the one of a build from a checkout.
const HELPER: &str =
    "identifier \"io.hebbian.ade.dictation\" or identifier \"io.hebbian.ade.dev.dictation\"";

/// The microphone, opened by a small app of its own, so that the person's yes
/// is that app's and not Dure's: macOS counts what runs in Dure's terminals
/// as Dure, and would let it record too.
pub struct HelperMicrophone {
    carried: PathBuf,
    folder: PathBuf,
}

impl HelperMicrophone {
    /// `carried` is the helper this app was built with, and `folder` where
    /// the copy that runs is kept.
    pub fn new(carried: PathBuf, folder: PathBuf) -> Self {
        Self { carried, folder }
    }

    fn connect(&self) -> std::io::Result<(UnixStream, Key)> {
        let requirement = HELPER.parse().map_err(std::io::Error::other)?;
        let identify = |path: &Path| dure_code_signature::sealed_code_hash(path, &requirement);
        let (place, hash) = placed(&self.carried, &self.folder, &identify)?;
        // Owner-only, and gone again once the helper has connected.
        let meeting = tempfile::Builder::new()
            .prefix("dure-dictation-")
            .tempdir()?;
        let socket = meeting.path().join("helper");
        let listener = UnixListener::bind(&socket)?;
        listener.set_nonblocking(true)?;
        let mut key = Key::default();
        getrandom::fill(&mut key).map_err(std::io::Error::other)?;
        let exact = format!("cdhash H\"{hash}\"")
            .parse()
            .map_err(std::io::Error::other)?;
        let is_the_copy = |token: &AuditToken| dure_code_signature::meets(token, &exact);
        let counter = Counter::open()?;
        open(&place, counter.name(), &socket)?;
        counter.hand_over(&key, is_the_copy, CONNECT_TIMEOUT)?;
        Ok((accept(&listener, is_the_copy)?, key))
    }
}

impl AudioSource for HelperMicrophone {
    fn start(&mut self, stop: &Stop) -> Result<Box<dyn Recording>, DictationError> {
        let failed = |error: std::io::Error| {
            DictationError::MicrophoneUnavailable(format!("the microphone's helper: {error}"))
        };
        let (stream, key) = self.connect().map_err(failed)?;
        // A helper that loses Dure ends, also while its question is open.
        let ends = stream.try_clone().map_err(failed)?;
        stop.on_stop(move || {
            let _ = ends.shutdown(Shutdown::Both);
        });
        follow(stream, &key)
    }
}

/// Launch Services makes the helper responsible for itself, which a child of
/// Dure would not be. Opened by its path: another Dure on this Mac may hold a
/// helper with the same identifier.
fn open(place: &Path, service: &str, socket: &Path) -> std::io::Result<()> {
    let opened = Command::new("/usr/bin/open")
        .args(["-g", "-n"])
        .arg(place)
        .arg("--args")
        .arg(service)
        .arg(socket)
        .stdin(Stdio::null())
        .output()?;
    if !opened.status.success() {
        let detail = String::from_utf8_lossy(&opened.stderr).trim().to_string();
        return Err(std::io::Error::other(detail));
    }
    Ok(())
}

/// The first caller that `trusts` accepts. Any other is hung up on. What comes
/// from it counts only when it is sealed under the key.
fn accept(
    listener: &UnixListener,
    trusts: impl Fn(&AuditToken) -> bool,
) -> std::io::Result<UnixStream> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((stream, _)) => {
                if socket_peer_audit_token(stream.as_fd()).is_ok_and(|token| trusts(&token)) {
                    stream.set_nonblocking(false)?;
                    return Ok(stream);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(error),
        }
    }
    Err(std::io::ErrorKind::TimedOut.into())
}
