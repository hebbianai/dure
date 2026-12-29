use std::net::Shutdown;
use std::os::fd::AsFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use dure_code_signature::AuditToken;
use hmux_local_platform::local_peer_identity::socket_peer_audit_token;

use super::handover::Counter;
use super::wire::Key;
use super::{copy::placed, recording::follow_with_fault_sink};
use crate::{AudioSource, DictationError, FaultSink, Recording, Stop};

/// A helper that has not connected by now will not.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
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
}

impl HelperMicrophone {
    /// `carried` is the helper this app was built with, and `folder` where
    /// the copy that runs is kept.
    pub fn new(carried: PathBuf, folder: PathBuf) -> Self {
        Self {
            carried,
            folder,
            on_fault: None,
        }
    }

    pub fn with_fault_sink(mut self, on_fault: FaultSink) -> Self {
        self.on_fault = Some(on_fault);
        self
    }

    fn connect(&self) -> std::io::Result<(UnixStream, Key)> {
        let requirement = HELPER.parse().map_err(std::io::Error::other)?;
        let identify = |path: &Path| dure_code_signature::sealed_code_hash(path, &requirement);
        let (place, hash) = placed(&self.carried, &self.folder, &identify)?;
        // Owner-only, and gone again once the helper has connected.
        let meeting = tempfile::Builder::new()
            .prefix("dure-dictation-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let socket = meeting.path().join("helper");
        let listener = UnixListener::bind(&socket)?;
        listener.set_nonblocking(true)?;
        let mut key = Key::default();
        getrandom::fill(&mut key).map_err(std::io::Error::other)?;
        let exact = format!("cdhash H\"{hash}\"")
            .parse()
            .map_err(std::io::Error::other)?;
        let is_the_copy = |token: &AuditToken| {
            dure_code_signature::meets(token, &exact) && dure_code_signature::hardened(token)
        };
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
        follow_with_fault_sink(stream, &key, self.on_fault.clone())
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

#[cfg(test)]
mod tests {
    use super::*;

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
