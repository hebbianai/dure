use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::{Captured, DictationError, DictationFault, Ended, Meter};

/// Nobody dictates this long in one breath; a recording left on stops
/// growing here instead of taking the machine's memory.
const LONGEST_RECORDING: Duration = Duration::from_secs(10 * 60);
/// Whoever shows the recording reads its level many times a second. When nobody
/// has for this long, nobody shows it any more.
const UNFOLLOWED: Duration = Duration::from_secs(10);
/// Speech at an arm's length sits near a tenth of full scale: this puts it
/// in the upper half of a meter.
const LEVEL_GAIN: f32 = 6.0;

/// Receives each classified dictation fault and its coalesced burst count off
/// the real-time audio thread.
pub type FaultSink = Arc<dyn Fn(DictationFault, u32) + Send + Sync>;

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
    /// A fault the stream survives; the recording keeps going.
    fn note(&self, _fault: DictationFault) {}
    fn fail(&self, detail: String);
}

#[derive(Default)]
struct Buffer {
    samples: Vec<f32>,
    // Includes sound already handed to the reader.
    total: usize,
}

/// The sound of one recording so far, whoever brings it.
pub(crate) struct Heard {
    format: Format,
    buffer: Mutex<Buffer>,
    first_input: Condvar,
    level: AtomicU32,
    ended: OnceLock<Ended>,
    failure: Mutex<Option<String>>,
    /// Wait-free counts of pending faults, drained off the audio callback thread.
    pending_faults: [AtomicU32; DictationFault::COUNT],
    on_fault: Option<FaultSink>,
    /// When the level was last read.
    followed: Mutex<Instant>,
}

impl Heard {
    #[cfg(test)]
    pub(crate) fn new(format: Format) -> Self {
        Self::with_fault_sink(format, None)
    }

    pub(crate) fn with_fault_sink(format: Format, on_fault: Option<FaultSink>) -> Self {
        Self {
            format,
            buffer: Mutex::default(),
            first_input: Condvar::new(),
            level: AtomicU32::new(0),
            ended: OnceLock::new(),
            failure: Mutex::new(None),
            pending_faults: std::array::from_fn(|_| AtomicU32::new(0)),
            on_fault,
            followed: Mutex::new(Instant::now()),
        }
    }

    /// The device can announce its format before it starts delivering audio.
    /// Keep the first buffer for the reader. Silence is a working input too.
    pub(crate) fn wait_for_input(&self, timeout: Duration) -> Result<(), DictationError> {
        let buffer = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
        let (buffer, _) = self
            .first_input
            .wait_timeout_while(buffer, timeout, |b| b.total == 0 && self.ended().is_none())
            .unwrap_or_else(|e| e.into_inner());
        if buffer.total > 0 {
            return Ok(());
        }
        drop(buffer);
        self.check_failure()?;
        if self.ended().is_some() {
            return Err(DictationError::NotRecording);
        }
        Err(DictationError::MicrophoneUnavailable(format!(
            "{}: no input from the microphone",
            DictationFault::SoundTimeout.code()
        )))
    }

    pub(crate) fn disconnected(&self) {
        let _buffer = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.ended.set(Ended::Gone);
        self.first_input.notify_one();
    }

    fn record_fault(&self, fault: DictationFault) {
        self.pending_faults[fault.index()].fetch_add(1, Ordering::Relaxed);
    }

    /// Delivers pending faults to `on_fault`. Called off the audio thread.
    pub(crate) fn flush_faults(&self) {
        let Some(on_fault) = &self.on_fault else {
            return;
        };
        for &fault in DictationFault::ALL {
            let count = self.pending_faults[fault.index()].swap(0, Ordering::Relaxed);
            if count > 0 {
                on_fault(fault, count);
            }
        }
    }

    fn drain(&self) -> (Captured, usize) {
        let mut buffer = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
        (
            Captured {
                samples: std::mem::take(&mut buffer.samples),
                channels: self.format.channels,
                sample_rate: self.format.sample_rate,
            },
            buffer.total,
        )
    }

    pub(crate) fn pending(&self) -> Option<Captured> {
        let (captured, _) = self.drain();
        (!captured.samples.is_empty()).then_some(captured)
    }

    pub(crate) fn take(&self) -> Result<Captured, DictationError> {
        self.flush_faults();
        let (captured, total) = self.drain();
        // A device that failed after it heard something still heard it.
        if total == 0 {
            self.check_failure()?;
        }
        Ok(captured)
    }

    fn check_failure(&self) -> Result<(), DictationError> {
        let mut slot = self.failure.lock().unwrap_or_else(|e| e.into_inner());
        match slot.take() {
            Some(detail) => Err(DictationError::RecordingFailed(detail)),
            None => Ok(()),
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
            if self.ended.set(Ended::Gone).is_ok() {
                self.record_fault(DictationFault::Unfollowed);
            }
            return;
        }
        let most = LONGEST_RECORDING.as_secs() as usize
            * self.format.sample_rate as usize
            * usize::from(self.format.channels);
        let mut buffer = self.buffer.lock().unwrap_or_else(|e| e.into_inner());
        let room = most.saturating_sub(buffer.total).min(data.len());
        buffer.samples.extend_from_slice(&data[..room]);
        let first = buffer.total == 0;
        buffer.total += room;
        if first && room > 0 {
            self.first_input.notify_one();
        }
        if buffer.total == most {
            let _ = self.ended.set(Ended::Full);
        }
        drop(buffer);
        let power: f32 = data.iter().map(|sample| sample * sample).sum();
        let level = ((power / data.len() as f32).sqrt() * LEVEL_GAIN).min(1.0);
        self.level.store(level.to_bits(), Ordering::Relaxed);
    }

    fn note(&self, fault: DictationFault) {
        if self.ended().is_none() {
            self.record_fault(fault);
        }
    }

    fn fail(&self, detail: String) {
        let mut slot = self.failure.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_none() {
            let fault =
                DictationFault::from_detail(&detail).unwrap_or(DictationFault::RecordingFailed);
            self.record_fault(fault);
            *slot = Some(detail);
        }
        drop(slot);
        self.disconnected();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_distinguishes_a_timeout_a_cancel_and_a_silent_buffer() {
        let format = Format {
            channels: 1,
            sample_rate: 16_000,
        };
        let stalled = Heard::new(format);
        stalled.hear(&[]);
        let timeout = stalled.wait_for_input(Duration::ZERO).unwrap_err();
        assert_eq!(
            DictationFault::from_error(&timeout),
            Some(DictationFault::SoundTimeout)
        );
        let cancelled = Heard::new(format);
        cancelled.disconnected();
        assert_eq!(
            cancelled.wait_for_input(Duration::ZERO),
            Err(DictationError::NotRecording)
        );
        let listening = Heard::new(format);
        listening.hear(&[0.0; 160]);
        listening.wait_for_input(Duration::ZERO).unwrap();
        assert_eq!(listening.pending().unwrap().samples, [0.0; 160]);
    }

    #[test]
    fn handing_off_audio_preserves_the_limit_and_prior_sound_on_failure() {
        let format = Format {
            channels: 1,
            sample_rate: 10,
        };
        let full = Heard::new(format);
        full.hear(&[0.25; 5_998]);
        assert_eq!(full.pending().unwrap().samples.len(), 5_998);
        assert!(full.pending().is_none());
        full.hear(&[0.5, 0.75, 1.0]);
        assert_eq!(full.ended(), Some(Ended::Full));
        assert_eq!(full.take().unwrap().samples, [0.5, 0.75]);

        let gone = Heard::new(format);
        gone.hear(&[0.25]);
        assert!(gone.pending().is_some());
        gone.fail("unplugged".into());
        assert!(gone.take().unwrap().samples.is_empty());
    }

    #[test]
    fn a_device_that_stops_and_a_full_recording_both_end_and_keep_what_was_heard() {
        let format = Format {
            channels: 1,
            sample_rate: 10,
        };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let stopped = Heard::with_fault_sink(
            format,
            Some(Arc::new(move |fault, count| {
                recorded.lock().unwrap().push((fault, count))
            })),
        );
        stopped.hear(&[0.5; 4]);
        assert_eq!(stopped.ended(), None);
        stopped.fail("device_not_available: unplugged".into());
        assert_eq!(stopped.ended(), Some(Ended::Gone));
        assert_eq!(stopped.take().unwrap().samples.len(), 4);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![(DictationFault::DeviceNotAvailable, 1)]
        );

        let full = Heard::new(format);
        full.hear(&[0.5; 5_999]);
        assert_eq!(full.ended(), None);
        full.hear(&[0.5; 5]);
        assert_eq!(full.ended(), Some(Ended::Full));
        assert_eq!(full.take().unwrap().samples.len(), 6_000);
    }

    #[test]
    fn a_noted_fault_keeps_the_recording_going_and_reports_the_fault_kind() {
        let format = Format {
            channels: 1,
            sample_rate: 16_000,
        };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let heard = Heard::with_fault_sink(
            format,
            Some(Arc::new(move |fault, count| {
                recorded.lock().unwrap().push((fault, count))
            })),
        );
        heard.hear(&[0.25, 0.5]);
        heard.note(DictationFault::Xrun);
        heard.note(DictationFault::Xrun);
        assert_eq!(heard.ended(), None);
        heard.hear(&[-0.25, 0.75]);
        let captured = heard.take().unwrap();
        assert_eq!(captured.samples, [0.25, 0.5, -0.25, 0.75]);
        assert_eq!(*seen.lock().unwrap(), vec![(DictationFault::Xrun, 2)]);
    }

    #[test]
    fn a_recording_nobody_follows_ends_and_keeps_what_was_heard() {
        let format = Format {
            channels: 1,
            sample_rate: 16_000,
        };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let heard = Heard::with_fault_sink(
            format,
            Some(Arc::new(move |fault, count| {
                recorded.lock().unwrap().push((fault, count))
            })),
        );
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
        assert_eq!(*seen.lock().unwrap(), vec![(DictationFault::Unfollowed, 1)]);
    }
}
