//! The helper itself. Dure opens it for one recording and names a service
//! and a socket. It checks who gives it the recording's key, asks the person
//! for the microphone where the system wants that, and hands the sound over
//! until Dure closes its side. It writes no file and keeps nothing.

use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::{Duration, Instant};

use block2::RcBlock;
use hmux_local_platform::local_peer_identity::socket_peer_audit_token;
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};

use super::caller::is_dure;
use super::handover;
use super::wire::{self, Said};
use crate::{DictationError, Format, Listener, microphone};

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: *const AnyObject;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: *const std::ffi::c_void;
    fn CFRunLoopGetMain() -> *mut std::ffi::c_void;
    fn CFRunLoopRunInMode(
        mode: *const std::ffi::c_void,
        seconds: f64,
        return_after_source_handled: u8,
    ) -> i32;
    fn CFRunLoopStop(rl: *mut std::ffi::c_void);
}

/// How long to wait for Dure to read the sound or close after an error.
const DURE_TIMEOUT: Duration = Duration::from_secs(10);

enum Event {
    Say(Said),
    Closed,
}

/// Hands the device's sound to the thread that writes it.
struct Teller(Sender<Event>);

impl Listener for Teller {
    fn hear(&self, samples: &[f32]) {
        let _ = self.0.send(Event::Say(Said::Sound(samples.to_vec())));
    }

    fn fail(&self, detail: String) {
        let _ = self.0.send(Event::Say(Said::Failed(detail)));
    }
}

/// Serves the one recording that the app that answers at `service` opened this
/// program for. False when what answers is not Dure's app: then no question is
/// asked and no device is touched.
pub fn serve(service: &str, socket: &Path) -> std::io::Result<bool> {
    after_key(service, |key| record(socket, key))
}

/// Even the permission query belongs to the recording, after the press.
fn after_key(
    service: &str,
    start: impl FnOnce(wire::Key) -> std::io::Result<bool>,
) -> std::io::Result<bool> {
    let Some(key) = handover::ask(service, is_dure, crate::MODEL_IDLE)? else {
        return Ok(false);
    };
    start(key)
}

fn record(socket: &Path, key: wire::Key) -> std::io::Result<bool> {
    // Only Dure has the key, whoever reads at the other end. But another one
    // there could open the microphone for nobody.
    let stream = UnixStream::connect(socket)?;
    if !socket_peer_audit_token(stream.as_fd()).is_ok_and(|token| is_dure(&token)) {
        return Ok(false);
    }
    capture(stream, key, |events| {
        if !allowed() {
            return Err(DictationError::MicrophoneNotAllowed);
        }
        microphone::open(|format: Format| {
            let _ = events.send(Event::Say(Said::Opened(format)));
            Arc::new(Teller(events.clone()))
        })
    })
}

fn capture<D>(
    stream: UnixStream,
    key: wire::Key,
    start: impl FnOnce(&Sender<Event>) -> Result<D, DictationError>,
) -> std::io::Result<bool> {
    stream.set_write_timeout(Some(DURE_TIMEOUT))?;
    let mut dure = wire::Teller::new(stream.try_clone()?, &key);
    let (events, happened) = mpsc::channel();
    let opening = Arc::new(AtomicBool::new(true));
    std::thread::spawn({
        let (events, opening) = (events.clone(), Arc::clone(&opening));
        move || {
            // Dure says nothing: this returns when it closes its side. A word
            // would be somebody else's, and ends it as well. A signal while
            // waiting for the person's permission answer never ends it early.
            let _ = wire::closes(&stream, None);
            let _ = events.send(Event::Closed);
            // Nobody waits for the person's answer any more.
            if opening.load(Ordering::SeqCst) {
                std::process::exit(0);
            }
        }
    });
    let started = start(&events);
    opening.store(false, Ordering::SeqCst);
    let device = match started {
        Ok(device) => device,
        Err(error) => {
            let reply = match error {
                DictationError::MicrophoneNotAllowed => Said::NotAllowed,
                DictationError::MicrophoneMissing => Said::NoMicrophone,
                DictationError::MicrophoneUnavailable(detail) => Said::Failed(detail),
                other => Said::Failed(other.to_string()),
            };
            dure.tell(&reply)?;
            // Dure may still need our live process to authenticate the socket.
            // Ignore any format or samples queued before opening failed.
            let until = Instant::now() + DURE_TIMEOUT;
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                if !matches!(happened.recv_timeout(left), Ok(Event::Say(_))) {
                    break;
                }
            }
            return Ok(true);
        }
    };
    while let Ok(Event::Say(said)) = happened.recv() {
        dure.tell(&said)?;
    }
    drop(device);
    // What the device gave before it closed.
    for event in happened.try_iter() {
        if let Event::Say(said) = event {
            dure.tell(&said)?;
        }
    }
    Ok(true)
}

/// Whether the person lets this program use the microphone. The system asks
/// them the first time, and this waits for the answer while pumping the main
/// run loop so macOS permission callbacks are never stalled.
fn allowed() -> bool {
    const NOT_ASKED: isize = 0;
    const ALLOWED: isize = 3;
    // SAFETY: AVFoundation's and CoreFoundation's constants are live globals,
    // and both messages are sent with the types the class declares.
    unsafe {
        let status: isize =
            msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: AVMediaTypeAudio];
        if status != NOT_ASKED {
            return status == ALLOWED;
        }
        let (answer, answered) = mpsc::channel();
        let block = RcBlock::new(move |granted: Bool| {
            let _ = answer.send(granted.as_bool());
            // SAFETY: CFRunLoopGetMain and CFRunLoopStop are thread-safe.
            CFRunLoopStop(CFRunLoopGetMain());
        });
        let _: () = msg_send![
            class!(AVCaptureDevice),
            requestAccessForMediaType: AVMediaTypeAudio,
            completionHandler: &*block
        ];
        // kCFRunLoopRunFinished: no sources or timers are registered in this mode,
        // so CFRunLoopRunInMode returns immediately instead of sleeping.
        const RUN_LOOP_FINISHED: i32 = 1;
        loop {
            match answered.try_recv() {
                Ok(granted) => return granted,
                Err(mpsc::TryRecvError::Disconnected) => return false,
                Err(mpsc::TryRecvError::Empty) => {
                    let result = CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 1);
                    if result == RUN_LOOP_FINISHED {
                        match answered.recv_timeout(Duration::from_millis(50)) {
                            Ok(granted) => return granted,
                            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn a_helper_without_a_key_never_reaches_permission_or_device_access() {
    let counter = handover::Counter::open().unwrap();
    let name = counter.name().to_owned();
    let waiting =
        std::thread::spawn(move || after_key(&name, |_| panic!("started without a recording key")));
    std::thread::sleep(Duration::from_millis(100));
    assert!(!waiting.is_finished());
    drop(counter);
    assert!(!matches!(waiting.join().unwrap(), Ok(true)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Stop;
    use crate::helper::{launch, recording};
    use std::os::unix::net::UnixListener;
    use std::process::{Child, Command};

    const SERVICE: &str = "DURE_TEST_DICTATION_SERVICE";
    const KEY: wire::Key = [7; 32];

    #[test]
    fn helper_process() {
        let Ok(service) = std::env::var(SERVICE) else {
            return;
        };
        let parent: u32 = std::env::var("DURE_TEST_PARENT").unwrap().parse().unwrap();
        let key = handover::ask(&service, |token| token[5] == parent, DURE_TIMEOUT)
            .unwrap()
            .unwrap();
        let socket = std::env::var_os("DURE_TEST_SOCKET").unwrap();
        let stream = UnixStream::connect(&socket).unwrap();
        assert_eq!(socket_peer_audit_token(stream.as_fd()).unwrap()[5], parent);
        capture(stream, key, |events| {
            std::fs::write(Path::new(&socket).with_extension("ready"), []).unwrap();
            let input = std::env::var("DURE_TEST_INPUT").unwrap();
            match input.as_str() {
                "denied" => Err(DictationError::MicrophoneNotAllowed),
                "missing" => Err(DictationError::MicrophoneMissing),
                "sound" | "failed" => {
                    events
                        .send(Event::Say(Said::Opened(Format {
                            channels: 1,
                            sample_rate: 16_000,
                        })))
                        .unwrap();
                    if input == "failed" {
                        return Err(DictationError::MicrophoneUnavailable("busy".into()));
                    }
                    Teller(events.clone()).hear(&[0.25; 320]);
                    Ok(())
                }
                _ => unreachable!(),
            }
        })
        .unwrap();
    }

    fn delayed_accept(input: &str) -> (Child, UnixStream) {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("helper");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let counter = handover::Counter::open().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "helper::program::tests::helper_process"])
            .env(SERVICE, counter.name())
            .env("DURE_TEST_PARENT", std::process::id().to_string())
            .env("DURE_TEST_SOCKET", &socket)
            .env("DURE_TEST_INPUT", input)
            .spawn()
            .unwrap();
        let stop = Stop::default();
        let until = Instant::now() + DURE_TIMEOUT;
        let pid = child.id();
        let trusts = |token: &dure_code_signature::AuditToken| token[5] == pid;
        counter.hand_over(&KEY, trusts, until, &stop).unwrap();
        while !socket.with_extension("ready").exists() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(10));
        }
        // Let the child send its reply before looking up its socket identity.
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            child.try_wait().unwrap(),
            None,
            "helper exited before accept"
        );
        let stream = launch::accept(&listener, trusts, &stop).unwrap();
        (child, stream)
    }

    fn exits(mut child: Child, within: Duration) {
        let until = Instant::now() + within;
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            if Instant::now() >= until {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("helper was still running after {within:?}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn immediate_refusal_survives_delayed_accept() {
        let (child, stream) = delayed_accept("denied");
        assert_eq!(
            recording::follow(stream, &KEY).err(),
            Some(DictationError::MicrophoneNotAllowed)
        );
        exits(child, Duration::from_secs(2));
    }

    #[test]
    fn missing_device_survives_delayed_accept() {
        let (child, stream) = delayed_accept("missing");
        assert_eq!(
            recording::follow(stream, &KEY).err(),
            Some(DictationError::MicrophoneMissing)
        );
        exits(child, Duration::from_secs(2));
    }

    #[test]
    fn recording_survives_delayed_accept_and_finishes() {
        let (child, stream) = delayed_accept("sound");
        let recording = recording::follow(stream, &KEY).unwrap();
        assert_eq!(recording.finish().unwrap().samples, [0.25; 320]);
        exits(child, Duration::from_secs(2));
    }

    #[test]
    fn opening_failure_expires_even_if_the_app_keeps_the_connection() {
        let (mut child, stream) = delayed_accept("failed");
        stream.set_read_timeout(Some(DURE_TIMEOUT)).unwrap();
        let mut from = wire::Hearer::new(&stream, &KEY);
        assert_eq!(from.hear().unwrap(), Some(Said::Failed("busy".into())));
        assert!(child.try_wait().unwrap().is_none());
        exits(child, DURE_TIMEOUT + Duration::from_secs(2));
        assert_eq!(from.hear().unwrap(), None);
    }
}
