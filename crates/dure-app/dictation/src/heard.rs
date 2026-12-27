use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::{Captured, DictationError, Ended, Meter};

/// Nobody dictates this long in one breath; a recording left on stops
/// growing here instead of taking the machine's memory.
const LONGEST_RECORDING: Duration = Duration::from_secs(10 * 60);
/// Whoever shows the recording reads its level many times a second. When nobody
/// has for this long, nobody shows it any more.
const UNFOLLOWED: Duration = Duration::from_secs(10);
/// Speech at an arm's length sits near a tenth of full scale: this puts it
/// in the upper half of a meter.
const LEVEL_GAIN: f32 = 6.0;

/// The shape a device gives its sound in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub channels: u16,
    pub sample_rate: u32,
}

/// What follows a device: it is told the format once, then hears every
/// stretch of sound, on the device's own thread.
pub trait Listener: Send + Sync + 'static {
    fn hear(&self, samples: &[f32]);
    fn fail(&self, detail: String);
}

/// The sound of one recording so far, whoever brings it.
pub(crate) struct Heard {
    format: Format,
    samples: Mutex<Vec<f32>>,
    level: AtomicU32,
    ended: OnceLock<Ended>,
    failure: Mutex<Option<String>>,
    /// When the level was last read.
    followed: Mutex<Instant>,
}

impl Heard {
    pub(crate) fn new(format: Format) -> Self {
        Self {
            format,
            samples: Mutex::new(Vec::new()),
            level: AtomicU32::new(0),
            ended: OnceLock::new(),
            failure: Mutex::new(None),
            followed: Mutex::new(Instant::now()),
        }
    }

    /// Hands over everything that was heard, and leaves nothing.
    pub(crate) fn take(&self) -> Result<Captured, DictationError> {
        let samples = std::mem::take(&mut *self.samples.lock().unwrap_or_else(|e| e.into_inner()));
        let failure = self
            .failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        // A device that failed after it heard something still heard it.
        match failure {
            Some(detail) if samples.is_empty() => Err(DictationError::RecordingFailed(detail)),
            _ => Ok(Captured {
                samples,
                channels: self.format.channels,
                sample_rate: self.format.sample_rate,
            }),
        }
    }
}

impl Meter for Heard {
    fn level(&self) -> f32 {
        *self.followed.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    fn ended(&self) -> Option<Ended> {
        self.ended.get().copied()
    }
}

impl Listener for Heard {
    fn hear(&self, data: &[f32]) {
        if data.is_empty() || self.ended().is_some() {
            return;
        }
        let followed = *self.followed.lock().unwrap_or_else(|e| e.into_inner());
        if followed.elapsed() > UNFOLLOWED {
            let _ = self.ended.set(Ended::Gone);
            return;
        }
        let most = LONGEST_RECORDING.as_secs() as usize
            * self.format.sample_rate as usize
            * usize::from(self.format.channels);
        let mut samples = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        let room = most.saturating_sub(samples.len()).min(data.len());
        samples.extend_from_slice(&data[..room]);
        if samples.len() == most {
            let _ = self.ended.set(Ended::Full);
        }
        let power: f32 = data.iter().map(|sample| sample * sample).sum();
        let level = ((power / data.len() as f32).sqrt() * LEVEL_GAIN).min(1.0);
        self.level.store(level.to_bits(), Ordering::Relaxed);
    }

    fn fail(&self, detail: String) {
        self.failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert(detail);
        let _ = self.ended.set(Ended::Gone);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_that_stops_and_a_full_recording_both_end_and_keep_what_was_heard() {
        let format = Format {
            channels: 1,
            sample_rate: 10,
        };
        let stopped = Heard::new(format);
        stopped.hear(&[0.5; 4]);
        assert_eq!(stopped.ended(), None);
        stopped.fail("unplugged".into());
        assert_eq!(stopped.ended(), Some(Ended::Gone));
        assert_eq!(stopped.take().unwrap().samples.len(), 4);

        let full = Heard::new(format);
        full.hear(&[0.5; 5_999]);
        assert_eq!(full.ended(), None);
        full.hear(&[0.5; 5]);
        assert_eq!(full.ended(), Some(Ended::Full));
        assert_eq!(full.take().unwrap().samples.len(), 6_000);
    }

    #[test]
    fn a_recording_nobody_follows_ends_and_keeps_what_was_heard() {
        let format = Format {
            channels: 1,
            sample_rate: 16_000,
        };
        let heard = Heard::new(format);
        // The last look, set back instead of waited for: a busy machine sleeps
        // longer than it was asked to.
        let looked = |ago: Duration| {
            *heard.followed.lock().unwrap() = Instant::now().checked_sub(ago).unwrap();
        };
        looked(UNFOLLOWED / 2);
        heard.hear(&[0.5; 4]);
        assert_eq!(heard.ended(), None);
        looked(UNFOLLOWED * 2);
        heard.level();
        heard.hear(&[0.5; 4]);
        assert_eq!(heard.ended(), None);
        looked(UNFOLLOWED * 2);
        heard.hear(&[0.5; 4]);
        assert_eq!(heard.ended(), Some(Ended::Gone));
        assert_eq!(heard.take().unwrap().samples.len(), 8);
    }
}
