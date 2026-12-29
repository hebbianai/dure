use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};

use crate::heard::Heard;
use crate::{
    AudioSource, Captured, DictationError, DictationFault, FaultSink, Format, Listener, Meter,
    Recording, Stop,
};

/// The system's default input device, opened by this process.
#[derive(Default)]
pub struct Microphone {
    on_fault: Option<FaultSink>,
}

impl Microphone {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_fault_sink(on_fault: FaultSink) -> Self {
        Self {
            on_fault: Some(on_fault),
        }
    }
}

/// A device that has not opened by now will not.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How soon after a recording has ended its device closes.
const END_POLL: Duration = Duration::from_millis(100);

impl AudioSource for Microphone {
    fn start(&mut self, cancel: &Stop) -> Result<Box<dyn Recording>, DictationError> {
        let started = std::time::Instant::now();
        let (opened, opening) = mpsc::channel();
        let (stop, stopped) = mpsc::channel::<()>();
        let on_fault = self.on_fault.clone();
        // The stream lives and dies on one thread: on some systems it may not
        // cross to another.
        let thread = std::thread::Builder::new()
            .name("dictation-microphone".into())
            .spawn(move || {
                match open(|format| Arc::new(Heard::with_fault_sink(format, on_fault))) {
                    Ok((stream, heard)) => {
                        let _ = opened.send(Ok(Arc::clone(&heard)));
                        until_over(&stopped, &heard);
                        drop(stream);
                        heard.flush_faults();
                    }
                    Err(error) => {
                        let _ = opened.send(Err(error));
                    }
                }
            })
            .map_err(|error| DictationError::MicrophoneUnavailable(error.to_string()))?;
        let heard = opening.recv_timeout(OPEN_TIMEOUT).map_err(|_| {
            DictationError::MicrophoneUnavailable("the device did not open".into())
        })??;
        let recording = MicrophoneRecording {
            heard,
            stop: Some(stop),
            thread: Some(thread),
        };
        let input = Arc::downgrade(&recording.heard);
        cancel.on_stop(move || {
            if let Some(heard) = input.upgrade() {
                heard.disconnected();
            }
        });
        recording
            .heard
            .wait_for_input(OPEN_TIMEOUT.saturating_sub(started.elapsed()))?;
        Ok(Box::new(recording))
    }
}

/// Until `finish`, until the recording is dropped, or until it has ended by
/// itself.
fn until_over(stopped: &Receiver<()>, heard: &Heard) {
    while heard.ended().is_none()
        && stopped.recv_timeout(END_POLL) == Err(RecvTimeoutError::Timeout)
    {
        heard.flush_faults();
    }
    heard.flush_faults();
}

/// Maps every `cpal::ErrorKind` to our closed diagnostics fault enum.
fn stream_fault(kind: cpal::ErrorKind) -> DictationFault {
    match kind {
        cpal::ErrorKind::Xrun => DictationFault::Xrun,
        cpal::ErrorKind::RealtimeDenied => DictationFault::RealtimeDenied,
        cpal::ErrorKind::DeviceChanged => DictationFault::DeviceChanged,
        cpal::ErrorKind::DeviceBusy => DictationFault::DeviceBusy,
        cpal::ErrorKind::DeviceNotAvailable => DictationFault::DeviceNotAvailable,
        cpal::ErrorKind::HostUnavailable => DictationFault::HostUnavailable,
        cpal::ErrorKind::InvalidInput => DictationFault::InvalidInput,
        cpal::ErrorKind::PermissionDenied => DictationFault::PermissionDenied,
        cpal::ErrorKind::ResourceExhausted => DictationFault::ResourceExhausted,
        cpal::ErrorKind::StreamInvalidated => DictationFault::StreamInvalidated,
        cpal::ErrorKind::UnsupportedConfig => DictationFault::UnsupportedConfig,
        cpal::ErrorKind::UnsupportedOperation => DictationFault::UnsupportedOperation,
        cpal::ErrorKind::BackendError => DictationFault::BackendError,
        cpal::ErrorKind::Other => DictationFault::Other,
        _ => DictationFault::Other,
    }
}

/// Whether the `cpal` stream keeps running after `kind` is reported.
///
/// Checked in `cpal` 0.18.2 on macOS (CoreAudio), Windows (WASAPI), Linux
/// (ALSA/PipeWire/JACK), iOS and Android (AAudio):
/// - `Xrun`: CoreAudio overload listener and WASAPI discontinuity flag keep
///   running; ALSA recovers via `prepare()` + `start()` and reports a new
///   error if recovery fails.
/// - `RealtimeDenied`: the stream runs at normal scheduling priority.
/// - `DeviceChanged`: emitted only when the backend automatically rerouted
///   a default-device stream (CoreAudio, PipeWire, iOS); backends that do not
///   reroute emit `StreamInvalidated` or `DeviceNotAvailable` instead.
///
/// Every other kind — including any future `#[non_exhaustive]` variant —
/// ends the recording.
fn stream_survives(kind: cpal::ErrorKind) -> bool {
    matches!(
        kind,
        cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged
    )
}

/// Routes a `cpal` stream error to `listener`: reports the stream survives
/// are noted without ending the recording; every other kind ends it.
fn report_stream_error<L: Listener>(error: &cpal::Error, listener: &L) {
    let fault = stream_fault(error.kind());
    if stream_survives(error.kind()) {
        listener.note(fault);
    } else {
        listener.fail(format!("{}: {error}", fault.code()));
    }
}

fn unavailable(error: cpal::Error) -> DictationError {
    /// E_ACCESSDENIED, which cpal hands on in its words only.
    const WINDOWS_DENIED: &str = "(os error -2147024891)";
    let detail = error.to_string();
    match error.kind() {
        cpal::ErrorKind::PermissionDenied => DictationError::MicrophoneNotAllowed,
        _ if detail.contains(WINDOWS_DENIED) => DictationError::MicrophoneNotAllowed,
        cpal::ErrorKind::DeviceNotAvailable => DictationError::MicrophoneMissing,
        kind => DictationError::MicrophoneUnavailable(format!(
            "{}: {detail}",
            stream_fault(kind).code()
        )),
    }
}

/// Opens the default input device for the listener `listener` makes for its
/// format. The sound flows until the stream is dropped, on this thread.
pub fn open<L: Listener>(
    listener: impl FnOnce(Format) -> Arc<L>,
) -> Result<(cpal::Stream, Arc<L>), DictationError> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or(DictationError::MicrophoneMissing)?;
    let supported = device.default_input_config().map_err(unavailable)?;
    let listener = listener(Format {
        channels: supported.channels(),
        sample_rate: supported.sample_rate(),
    });
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let stream = match sample_format {
        SampleFormat::F32 => listen::<f32, L>(&device, config, &listener),
        SampleFormat::I16 => listen::<i16, L>(&device, config, &listener),
        SampleFormat::U16 => listen::<u16, L>(&device, config, &listener),
        SampleFormat::I32 => listen::<i32, L>(&device, config, &listener),
        SampleFormat::I8 => listen::<i8, L>(&device, config, &listener),
        SampleFormat::U8 => listen::<u8, L>(&device, config, &listener),
        other => Err(DictationError::MicrophoneUnavailable(format!(
            "{}: unsupported sample format {other}",
            DictationFault::UnsupportedConfig.code()
        ))),
    }?;
    stream.play().map_err(unavailable)?;
    Ok((stream, listener))
}

fn listen<T, L: Listener>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    listener: &Arc<L>,
) -> Result<cpal::Stream, DictationError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let on_data = Arc::clone(listener);
    let on_error = Arc::clone(listener);
    let mut converted = Vec::new();
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                converted.clear();
                converted.extend(data.iter().map(|sample| f32::from_sample(*sample)));
                on_data.hear(&converted);
            },
            move |error| report_stream_error(&error, on_error.as_ref()),
            None,
        )
        .map_err(unavailable)
}

struct MicrophoneRecording {
    heard: Arc<Heard>,
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl MicrophoneRecording {
    /// Closes the device and waits until it has.
    fn close(&mut self) {
        self.stop = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Recording for MicrophoneRecording {
    fn meter(&self) -> Arc<dyn Meter> {
        self.heard.clone()
    }

    fn drain(&self) -> Option<Captured> {
        self.heard.pending()
    }

    fn finish(mut self: Box<Self>) -> Result<Captured, DictationError> {
        self.close();
        self.heard.take()
    }
}

impl Drop for MicrophoneRecording {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::Ended;

    #[test]
    fn the_device_closes_when_the_recording_ends_by_itself_and_when_it_is_stopped() {
        let format = Format {
            channels: 1,
            sample_rate: 10,
        };
        let device = |heard: &Arc<Heard>| {
            let (stop, stopped) = mpsc::channel::<()>();
            let (closed, closing) = mpsc::channel();
            let heard = Arc::clone(heard);
            std::thread::spawn(move || {
                until_over(&stopped, &heard);
                let _ = closed.send(());
            });
            (stop, closing)
        };
        let full = Arc::new(Heard::new(format));
        let (_held, closing) = device(&full);
        assert!(closing.recv_timeout(Duration::from_millis(300)).is_err());
        full.hear(&[0.5; 6_000]);
        closing.recv_timeout(Duration::from_secs(5)).unwrap();
        let (stop, closing) = device(&Arc::new(Heard::new(format)));
        drop(stop);
        closing.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn survivable_stream_faults_keep_recording_and_preserve_sound_before_and_after() {
        let format = Format {
            channels: 1,
            sample_rate: 16_000,
        };
        let survivable = [
            (cpal::ErrorKind::Xrun, DictationFault::Xrun),
            (
                cpal::ErrorKind::RealtimeDenied,
                DictationFault::RealtimeDenied,
            ),
            (
                cpal::ErrorKind::DeviceChanged,
                DictationFault::DeviceChanged,
            ),
        ];
        for (kind, expected_fault) in survivable {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&seen);
            let heard = Heard::with_fault_sink(
                format,
                Some(Arc::new(move |fault, count| {
                    sink.lock().unwrap().push((fault, count))
                })),
            );
            heard.hear(&[0.2, 0.4]);
            report_stream_error(&cpal::Error::new(kind), &heard);
            assert_eq!(heard.ended(), None, "{kind:?} must not end the recording");
            heard.hear(&[-0.3, 0.6]);
            let captured = heard.take().unwrap();
            assert_eq!(captured.samples, [0.2, 0.4, -0.3, 0.6], "{kind:?}");
            assert_eq!(*seen.lock().unwrap(), vec![(expected_fault, 1)], "{kind:?}");
        }
    }

    #[test]
    fn every_fatal_stream_fault_ends_the_recording_and_keeps_what_was_heard_before_it() {
        let format = Format {
            channels: 1,
            sample_rate: 16_000,
        };
        let fatal = [
            (cpal::ErrorKind::DeviceBusy, DictationFault::DeviceBusy),
            (
                cpal::ErrorKind::DeviceNotAvailable,
                DictationFault::DeviceNotAvailable,
            ),
            (
                cpal::ErrorKind::HostUnavailable,
                DictationFault::HostUnavailable,
            ),
            (cpal::ErrorKind::InvalidInput, DictationFault::InvalidInput),
            (
                cpal::ErrorKind::PermissionDenied,
                DictationFault::PermissionDenied,
            ),
            (
                cpal::ErrorKind::ResourceExhausted,
                DictationFault::ResourceExhausted,
            ),
            (
                cpal::ErrorKind::StreamInvalidated,
                DictationFault::StreamInvalidated,
            ),
            (
                cpal::ErrorKind::UnsupportedConfig,
                DictationFault::UnsupportedConfig,
            ),
            (
                cpal::ErrorKind::UnsupportedOperation,
                DictationFault::UnsupportedOperation,
            ),
            (cpal::ErrorKind::BackendError, DictationFault::BackendError),
            (cpal::ErrorKind::Other, DictationFault::Other),
        ];
        for (kind, expected_fault) in fatal {
            // With audio already heard: stops and keeps what was heard before it.
            let seen = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&seen);
            let heard = Heard::with_fault_sink(
                format,
                Some(Arc::new(move |fault, count| {
                    sink.lock().unwrap().push((fault, count))
                })),
            );
            heard.hear(&[0.2, 0.4]);
            report_stream_error(&cpal::Error::new(kind), &heard);
            assert_eq!(heard.ended(), Some(Ended::Gone), "{kind:?}");
            heard.hear(&[0.9, 0.9]);
            let captured = heard.take().unwrap();
            assert_eq!(captured.samples, [0.2, 0.4], "{kind:?}");
            assert_eq!(*seen.lock().unwrap(), vec![(expected_fault, 1)], "{kind:?}");

            // With no audio heard: fails with RecordingFailed carrying the fault code.
            let empty = Heard::new(format);
            report_stream_error(&cpal::Error::new(kind), &empty);
            assert_eq!(empty.ended(), Some(Ended::Gone), "{kind:?}");
            let error = empty.take().unwrap_err();
            assert_eq!(error.code(), "recording_failed", "{kind:?}");
            assert_eq!(
                DictationFault::from_error(&error),
                Some(expected_fault),
                "{kind:?}"
            );
        }
    }
}
