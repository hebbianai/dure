use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::{Captured, DictationError, Ended, Meter};

/// Nobody dictates this long in one breath; a recording left on stops
/// growing here instead of taking the machine's memory.
const LONGEST_RECORDING: Duration = Duration::from_secs(10 * 60);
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
}

impl Heard {
    pub(crate) fn new(format: Format) -> Self {
        Self {
            format,
            samples: Mutex::new(Vec::new()),
            level: AtomicU32::new(0),
            ended: OnceLock::new(),
            failure: Mutex::new(None),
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
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    fn ended(&self) -> Option<Ended> {
        self.ended.get().copied()
    }
}

impl Listener for Heard {
    fn hear(&self, data: &[f32]) {
        if data.is_empty() {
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
}
