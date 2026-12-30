use std::io;
use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use dure_code_signature::AuditToken;
use hmux_local_platform::local_peer_identity::socket_peer_audit_token;

use super::copy::{Placement, placed};
use super::handover::Counter;
use super::recording::follow_with_fault_sink;
use super::wire::Key;
use crate::{AudioSource, DictationError, FaultSink, Recording, Stop};

/// A helper that has not connected by now will not.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// A launch in progress can still finish. A stale one gets only a small
/// fraction of the normal launch timeout before we use a fresh helper.
const PREPARED_TIMEOUT: Duration = Duration::from_millis(250);
const RELEASED_HELPER: &str = dure_code_signature::released!("io.hebbian.ade.dictation");
/// The release refuses an app that holds this one
/// (scripts/lib/macos-dictation-helper.mjs).
const DEVELOPMENT_HELPER: &str = "identifier \"io.hebbian.ade.dev.dictation\"";
/// Decided as scripts/stage-dictation-helper.mjs decides which helper it builds
/// into this app. A release compiles `dure` before its signing step, so without
/// the identity (#5268), and says `DURE_DICTATION_HELPER=released` instead.
const OPENS_RELEASED_HELPER: bool = signs_a_release(option_env!("APPLE_SIGNING_IDENTITY"))
    || names_the_released_helper(option_env!("DURE_DICTATION_HELPER"));
const HELPER: &str = if OPENS_RELEASED_HELPER {
    RELEASED_HELPER
} else {
    DEVELOPMENT_HELPER
};
/// The bundle identifier of the helper app this build opens: release under a
/// Developer ID, development otherwise (scripts/lib/macos-dictation-helper.mjs).
pub const HELPER_BUNDLE_ID: &str = if OPENS_RELEASED_HELPER {
    "io.hebbian.ade.dictation"
} else {
    "io.hebbian.ade.dev.dictation"
};

/// Only the exact word counts. The released helper is the stricter of the two:
/// an app that wants it opens no helper of a checkout.
const fn names_the_released_helper(value: Option<&str>) -> bool {
    const RELEASED: &[u8] = b"released";
    let Some(value) = value else {
        return false;
    };
    let value = value.as_bytes();
    if value.len() != RELEASED.len() {
        return false;
    }
    let mut at = 0;
    while at < RELEASED.len() {
        if value[at] != RELEASED[at] {
            return false;
        }
        at += 1;
    }
    true
}

const fn signs_a_release(identity: Option<&str>) -> bool {
    const DEVELOPER_ID: &[u8] = b"Developer ID Application: ";
    let Some(identity) = identity else {
        return false;
    };
    let identity = identity.as_bytes();
    let mut at = 0;
    while at < DEVELOPER_ID.len() {
        if at == identity.len() || identity[at] != DEVELOPER_ID[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// The microphone, opened by a small app of its own, so that the person's yes
/// is that app's and not Dure's: macOS counts what runs in Dure's terminals
/// as Dure, and would let it record too.
pub struct HelperMicrophone {
    carried: PathBuf,
    folder: PathBuf,
    on_fault: Option<FaultSink>,
    prepared: Option<Meeting>,
}

impl HelperMicrophone {
    /// `carried` is the helper this app was built with, and `folder` where
    /// the copy that runs is kept.
    pub fn new(carried: PathBuf, folder: PathBuf) -> Self {
        Self {
            carried,
            folder,
            on_fault: None,
            prepared: None,
        }
    }

    pub fn with_fault_sink(mut self, on_fault: FaultSink) -> Self {
        self.on_fault = Some(on_fault);
        self
    }
}

fn verified_copy(
    carried: &Path,
    folder: &Path,
    placement: Placement,
) -> io::Result<(PathBuf, String)> {
    let requirement = HELPER.parse().map_err(io::Error::other)?;
    placed(carried, folder, placement, &|path| {
        dure_code_signature::sealed_code_hash(path, &requirement)
    })
}

fn failed(error: io::Error) -> DictationError {
    DictationError::MicrophoneUnavailable(format!("the microphone's helper: {error}"))
}

/// Dure owns the service and the rendezvous until the next press or model
/// unload. The launch thread owns neither. The helper can queue its request
/// here, but only a press can answer it.
struct Meeting {
    launched: Instant,
    counter: Counter,
    listener: UnixListener,
    _directory: tempfile::TempDir,
    opened: mpsc::Receiver<io::Result<()>>,
}

impl Meeting {
    fn launch(place: PathBuf) -> io::Result<Self> {
        Self::begin(move |name, socket| open(&place, name, socket))
    }

    fn begin(
        launch: impl FnOnce(&str, &Path) -> io::Result<()> + Send + 'static,
    ) -> io::Result<Self> {
        // Owner-only, and gone again once the helper has connected.
        let meeting = tempfile::Builder::new()
            .prefix("dure-dictation-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let socket = meeting.path().join("helper");
        let listener = UnixListener::bind(&socket)?;
        listener.set_nonblocking(true)?;
        let counter = Counter::open()?;
        let name = counter.name().to_owned();
        let launched = Instant::now();
        let (send, opened) = mpsc::channel();
        std::thread::Builder::new()
            .name("dictation-launch".into())
            .spawn(move || {
                let _ = send.send(launch(&name, &socket));
            })?;
        Ok(Self {
            launched,
            counter,
            listener,
            _directory: meeting,
            opened,
        })
    }

    fn grant(
        self,
        stop: &Stop,
        trusts: &impl Fn(&AuditToken) -> bool,
        timeout: Duration,
    ) -> io::Result<(Self, Key)> {
        // The helper starts its own idle clock when it asks. Discard a
        // launch too old to allow the whole handover, even if the model's
        // idle timer (which starts after transcription) has not fired yet.
        let until = Instant::now() + timeout;
        if until >= self.launched + crate::MODEL_IDLE {
            return Err(io::ErrorKind::TimedOut.into());
        }
        loop {
            let left = remaining(until, stop)?;
            match self
                .opened
                .recv_timeout(left.min(Duration::from_millis(20)))
            {
                Ok(result) => break result?,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        let mut key = Key::default();
        getrandom::fill(&mut key).map_err(io::Error::other)?;
        self.counter.hand_over(&key, trusts, until, stop)?;
        Ok((self, key))
    }
}

fn remaining(until: Instant, stop: &Stop) -> io::Result<Duration> {
    if stop.stopped() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    until
        .checked_duration_since(Instant::now())
        .ok_or(io::ErrorKind::TimedOut.into())
}

fn record(
    prepared: Option<Meeting>,
    stop: &Stop,
    trusts: impl Fn(&AuditToken) -> bool,
    fresh: impl FnOnce() -> io::Result<Meeting>,
    on_fault: Option<FaultSink>,
) -> Result<Box<dyn Recording>, DictationError> {
    // A successful handover commits to this helper. It may already have
    // connected and opened the device by the time we accept the socket.
    let ready = prepared.and_then(|meeting| meeting.grant(stop, &trusts, PREPARED_TIMEOUT).ok());
    let (meeting, key) = match ready {
        Some(ready) => ready,
        None if stop.stopped() => return Err(DictationError::NotRecording),
        None => fresh()
            .and_then(|meeting| meeting.grant(stop, &trusts, CONNECT_TIMEOUT))
            .map_err(failed)?,
    };
    let stream = accept(&meeting.listener, trusts, stop).map_err(failed)?;
    drop(meeting);
    let ends = stream.try_clone().map_err(failed)?;
    stop.on_stop(move || {
        let _ = ends.shutdown(Shutdown::Both);
    });
    follow_with_fault_sink(stream, &key, on_fault)
}

impl AudioSource for HelperMicrophone {
    fn keep_warm(&mut self, warm: bool) {
        if !warm {
            self.prepared = None;
        } else if self.prepared.is_none() {
            // Check signatures off the transcription thread. Only a press
            // can repair the copy, even when it races this check.
            let carried = self.carried.clone();
            let folder = self.folder.clone();
            self.prepared = Meeting::begin(move |name, socket| {
                let (place, _) = verified_copy(&carried, &folder, Placement::ExistingOnly)?;
                open(&place, name, socket)
            })
            .ok();
        }
    }

    fn start(&mut self, stop: &Stop) -> Result<Box<dyn Recording>, DictationError> {
        let prepared = self.prepared.take();
        let (place, hash) = verified_copy(&self.carried, &self.folder, Placement::InstallIfNeeded)
            .map_err(failed)?;
        let exact = format!("cdhash H\"{hash}\"")
            .parse()
            .map_err(io::Error::other)
            .map_err(failed)?;
        let is_the_copy = |token: &AuditToken| {
            dure_code_signature::meets(token, &exact) && dure_code_signature::hardened(token)
        };
        record(
            prepared,
            stop,
            is_the_copy,
            || Meeting::launch(place),
            self.on_fault.clone(),
        )
    }
}

/// Launch Services makes the helper responsible for itself, which a child of
/// Dure would not be. Opened by its path: another Dure on this Mac may hold a
/// helper with the same identifier.
fn open(place: &Path, service: &str, socket: &Path) -> io::Result<()> {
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
        return Err(io::Error::other(detail));
    }
    Ok(())
}

/// The first caller that `trusts` accepts. Any other is hung up on. What comes
/// from it counts only when it is sealed under the key.
pub(super) fn accept(
    listener: &UnixListener,
    trusts: impl Fn(&AuditToken) -> bool,
    stop: &Stop,
) -> io::Result<UnixStream> {
    let deadline = Instant::now() + CONNECT_TIMEOUT;
    loop {
        remaining(deadline, stop)?;
        match listener.accept() {
            Ok((stream, _)) => {
                if socket_peer_audit_token(stream.as_fd()).is_ok_and(|token| trusts(&token)) {
                    stream.set_nonblocking(false)?;
                    return Ok(stream);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::{
        handover::ask,
        wire::{Said, Teller, closes},
    };
    use crate::Format;

    fn here(token: &AuditToken) -> bool {
        token[5] == std::process::id()
    }

    // The test peer uses the real handover and socket but no permission or device APIs.
    fn synthetic(reply: Said, delay: Duration) -> io::Result<Meeting> {
        Meeting::begin(move |service, socket| {
            let name = service.to_owned();
            let path = socket.to_owned();
            std::thread::spawn(move || {
                let Ok(Some(key)) = ask(&name, here, CONNECT_TIMEOUT) else {
                    return;
                };
                std::thread::sleep(delay);
                let Ok(peer) = UnixStream::connect(path) else {
                    return;
                };
                let mut tell = Teller::new(&peer, &key);
                if tell.tell(&reply).is_ok() && matches!(reply, Said::Opened(_)) {
                    let _ = tell.tell(&Said::Sound(vec![0.25; 320]));
                }
                // Keep the peer present for the socket identity check.
                closes(&peer, Some(CONNECT_TIMEOUT));
            });
            Ok(())
        })
    }

    fn working() -> io::Result<Meeting> {
        synthetic(
            Said::Opened(Format {
                channels: 1,
                sample_rate: 16_000,
            }),
            Duration::ZERO,
        )
    }

    #[test]
    fn an_in_progress_launch_joins_the_press_without_another_launch() {
        let meeting = working().unwrap();
        let recording = record(
            Some(meeting),
            &Stop::default(),
            here,
            || panic!("second launch"),
            None,
        )
        .unwrap();
        assert_eq!(recording.drain().unwrap().samples, [0.25; 320]);
    }

    #[test]
    fn a_slow_connection_after_handover_cannot_start_a_second_helper() {
        let meeting = synthetic(
            Said::Opened(Format {
                channels: 1,
                sample_rate: 16_000,
            }),
            PREPARED_TIMEOUT + Duration::from_millis(50),
        )
        .unwrap();
        let recording = record(
            Some(meeting),
            &Stop::default(),
            here,
            || panic!("second grant"),
            None,
        )
        .unwrap();
        assert_eq!(recording.drain().unwrap().samples, [0.25; 320]);
    }

    #[test]
    fn a_failed_or_silent_helper_gets_one_fresh_start() {
        let mut expired = working().unwrap();
        expired.launched -= crate::MODEL_IDLE;
        for meeting in [
            expired,
            Meeting::begin(|_, _| Err(io::ErrorKind::NotFound.into())).unwrap(),
            Meeting::begin(|_, _| Ok(())).unwrap(),
        ] {
            let recording = record(Some(meeting), &Stop::default(), here, working, None).unwrap();
            assert_eq!(recording.drain().unwrap().samples, [0.25; 320]);
        }
    }

    #[test]
    fn a_refused_identity_falls_back_but_a_permission_refusal_does_not() {
        let first = std::cell::Cell::new(true);
        let trusts = |token: &AuditToken| !first.replace(false) && here(token);
        let recording = record(
            Some(working().unwrap()),
            &Stop::default(),
            trusts,
            working,
            None,
        )
        .unwrap();
        assert_eq!(recording.drain().unwrap().samples, [0.25; 320]);
        let refusal = synthetic(Said::NotAllowed, Duration::ZERO).unwrap();
        assert_eq!(
            record(
                Some(refusal),
                &Stop::default(),
                here,
                || panic!("retried a refusal"),
                None
            )
            .err(),
            Some(DictationError::MicrophoneNotAllowed)
        );
    }

    #[test]
    fn cancelling_at_the_press_never_retries() {
        let stop = Stop::default();
        let result = record(
            Some(working().unwrap()),
            &stop,
            |token| {
                stop.stop();
                here(token)
            },
            || panic!("retried a cancellation"),
            None,
        );
        assert_eq!(result.err(), Some(DictationError::NotRecording));
    }

    /// A sealed app with `identifier` and no team, as anybody can make one.
    fn sealed(root: &Path, identifier: &str) -> PathBuf {
        let app = root.join(format!("{identifier}.app"));
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::copy("/usr/bin/true", app.join("Contents/MacOS/sample")).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            format!(
                "<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>sample</string>\
                 <key>CFBundleIdentifier</key><string>{identifier}</string></dict></plist>"
            ),
        )
        .unwrap();
        let signed = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&app)
            .status()
            .unwrap();
        assert!(signed.success());
        app
    }

    #[test]
    fn a_release_opens_no_helper_that_only_has_the_right_name() {
        let root = tempfile::tempdir().unwrap();
        let development = sealed(root.path(), "io.hebbian.ade.dev.dictation");
        let named = sealed(root.path(), "io.hebbian.ade.dictation");
        let accepts = |rule: &str, app: &Path| {
            dure_code_signature::sealed_code_hash(app, &rule.parse().unwrap()).is_some()
        };
        assert!(!accepts(RELEASED_HELPER, &development));
        assert!(!accepts(RELEASED_HELPER, &named));
        assert!(accepts(DEVELOPMENT_HELPER, &development));
        assert!(!accepts(DEVELOPMENT_HELPER, &named));
    }

    #[test]
    fn only_a_build_under_a_developer_id_is_a_release() {
        assert!(signs_a_release(Some(
            "Developer ID Application: Someone (ABCDE12345)"
        )));
        for other in [
            None,
            Some(""),
            Some("-"),
            Some("Apple Development: Someone"),
        ] {
            assert!(!signs_a_release(other), "{other:?}");
        }
        assert!(
            HELPER.contains(&format!("identifier \"{HELPER_BUNDLE_ID}\"")),
            "{HELPER} must name {HELPER_BUNDLE_ID}"
        );
    }

    #[test]
    fn a_release_compiled_before_its_signing_step_names_the_released_helper() {
        assert!(names_the_released_helper(Some("released")));
        for other in [
            None,
            Some(""),
            Some("release"),
            Some("released "),
            Some("development"),
        ] {
            assert!(!names_the_released_helper(other), "{other:?}");
        }
    }
}
