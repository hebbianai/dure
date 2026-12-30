use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::DictationError;

/// Sound as a device gave it: interleaved frames at the device's own rate.
#[derive(Debug, Clone, PartialEq)]
pub struct Captured {
    pub samples: Vec<f32>,
    pub channels: u16,
    pub sample_rate: u32,
}

/// Ends one dictation from any thread, whatever it is waiting for: the
/// person's answer to the system, or the engine.
#[derive(Default)]
pub struct Stop {
    stopped: AtomicBool,
    wake: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Stop {
    pub fn stop(&self) {
        let wake = {
            let mut wake = self.wake.lock().unwrap_or_else(|lost| lost.into_inner());
            self.stopped.store(true, Ordering::SeqCst);
            wake.take()
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Runs `wake` at the stop, or now when that was already.
    pub fn on_stop(&self, wake: impl FnOnce() + Send + 'static) {
        let mut slot = self.wake.lock().unwrap_or_else(|lost| lost.into_inner());
        if self.stopped() {
            drop(slot);
            wake();
        } else {
            *slot = Some(Box::new(wake));
        }
    }
}

/// Where speech comes from: the microphone in the app, a file in a test.
pub trait AudioSource: Send {
    /// While the model stays loaded after a reading, the source may prepare
    /// its next start. Only start may ask permission or open a device.
    fn keep_warm(&mut self, _warm: bool) {}

    /// Gives up with an error soon after `stop`, where opening waits for a
    /// person.
    fn start(&mut self, stop: &Stop) -> Result<Box<dyn Recording>, DictationError>;
}

/// What a recording that is going on shows. It is read from any thread and
/// never waits for the recording. A recording whose level nobody reads any more
/// ends by itself.
pub trait Meter: Send + Sync {
    /// How loud the last moment was, 0 to 1.
    fn level(&self) -> f32;
    /// Why nothing more is heard, once that is so.
    fn ended(&self) -> Option<Ended>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The recording is as long as one may be.
    Full,
    /// The device stopped, or nobody follows the recording any more.
    Gone,
}

/// One recording that is going on. It closes its device as soon as its meter
/// says it has ended. Dropping it stops the device and throws the sound away.
pub trait Recording: Send {
    fn meter(&self) -> Arc<dyn Meter>;
    /// Takes the sound since the previous call without stopping the device.
    /// Sources with no intermediate samples deliver everything at finish.
    fn drain(&self) -> Option<Captured> {
        None
    }
    /// Stops the device and hands over the remaining sound.
    fn finish(self: Box<Self>) -> Result<Captured, DictationError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_wakes_what_waits_and_what_begins_to_wait_after_it() {
        let stop = Stop::default();
        let woken = Arc::new(Mutex::new(0));
        let wake = || {
            let woken = Arc::clone(&woken);
            move || *woken.lock().unwrap() += 1
        };
        stop.on_stop(wake());
        assert_eq!((stop.stopped(), *woken.lock().unwrap()), (false, 0));
        stop.stop();
        stop.stop();
        assert_eq!((stop.stopped(), *woken.lock().unwrap()), (true, 1));
        stop.on_stop(wake());
        assert_eq!(*woken.lock().unwrap(), 2);
    }
}
