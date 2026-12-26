//! The helper itself. Dure opens it for one recording and names a service
//! and a socket. It checks who gives it the recording's key, asks the person
//! for the microphone where the system wants that, and hands the sound over
//! until Dure closes its side. It writes no file and keeps nothing.

use std::io::Read;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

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

/// Dure hands over the key at once, and reads the sound as it comes.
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
    let Some(key) = handover::ask(service, is_dure, DURE_TIMEOUT)? else {
        return Ok(false);
    };
    // Only Dure has the key, whoever reads at the other end. But another one
    // there could open the microphone for nobody.
    let stream = UnixStream::connect(socket)?;
    if !socket_peer_audit_token(stream.as_fd()).is_ok_and(|token| is_dure(&token)) {
        return Ok(false);
    }
    stream.set_write_timeout(Some(DURE_TIMEOUT))?;
    let mut dure = wire::Teller::new(stream.try_clone()?, &key);
    let (events, happened) = mpsc::channel();
    let open = Arc::new(AtomicBool::new(false));
    std::thread::spawn({
        let mut from = stream.try_clone()?;
        let (events, open) = (events.clone(), Arc::clone(&open));
        move || {
            // Dure says nothing: this returns when it closes its side. A word
            // would be somebody else's, and ends it as well.
            let _ = from.read(&mut [0u8; 1]);
            let _ = events.send(Event::Closed);
            // Nobody waits for the person's answer any more.
            if !open.load(Ordering::SeqCst) {
                std::process::exit(0);
            }
        }
    });
    if !allowed() {
        dure.tell(&Said::NotAllowed)?;
        return Ok(true);
    }
    let teller = |format: Format| {
        let _ = events.send(Event::Say(Said::Opened(format)));
        Arc::new(Teller(events.clone()))
    };
    let device = match microphone::open(teller) {
        Ok((device, _)) => device,
        Err(DictationError::MicrophoneMissing) => {
            dure.tell(&Said::NoMicrophone)?;
            return Ok(true);
        }
        Err(DictationError::MicrophoneUnavailable(detail)) => {
            dure.tell(&Said::Failed(detail))?;
            return Ok(true);
        }
        Err(error) => {
            dure.tell(&Said::Failed(error.to_string()))?;
            return Ok(true);
        }
    };
    open.store(true, Ordering::SeqCst);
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
/// them the first time, and this waits for the answer.
fn allowed() -> bool {
    const NOT_ASKED: isize = 0;
    const ALLOWED: isize = 3;
    // SAFETY: AVFoundation's constant is a live string, and both messages are
    // sent with the types the class declares.
    unsafe {
        let status: isize =
            msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: AVMediaTypeAudio];
        if status != NOT_ASKED {
            return status == ALLOWED;
        }
        let (answer, answered) = mpsc::channel();
        let block = RcBlock::new(move |granted: Bool| {
            let _ = answer.send(granted.as_bool());
        });
        let _: () = msg_send![
            class!(AVCaptureDevice),
            requestAccessForMediaType: AVMediaTypeAudio,
            completionHandler: &*block
        ];
        answered.recv().unwrap_or(false)
    }
}
