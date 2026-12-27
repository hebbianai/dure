use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};

use crate::heard::Heard;
use crate::{AudioSource, Captured, DictationError, Format, Listener, Meter, Recording, Stop};

/// The system's default input device, opened by this process.
pub struct Microphone;

/// A device that has not opened by now will not.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How soon after a recording has ended its device closes.
const END_POLL: Duration = Duration::from_millis(100);

impl AudioSource for Microphone {
    fn start(&mut self, _: &Stop) -> Result<Box<dyn Recording>, DictationError> {
        let (opened, opening) = mpsc::channel();
        let (stop, stopped) = mpsc::channel::<()>();
        // The stream lives and dies on one thread: on some systems it may not
        // cross to another.
        let thread = std::thread::Builder::new()
            .name("dictation-microphone".into())
            .spawn(move || match open(|format| Arc::new(Heard::new(format))) {
                Ok((stream, heard)) => {
                    let _ = opened.send(Ok(Arc::clone(&heard)));
                    until_over(&stopped, &heard);
                    drop(stream);
                }
                Err(error) => {
                    let _ = opened.send(Err(error));
                }
            })
            .map_err(|error| DictationError::MicrophoneUnavailable(error.to_string()))?;
        let heard = opening.recv_timeout(OPEN_TIMEOUT).map_err(|_| {
            DictationError::MicrophoneUnavailable("the device did not open".into())
        })??;
        Ok(Box::new(MicrophoneRecording {
            heard,
            stop: Some(stop),
            thread: Some(thread),
        }))
    }
}

/// Until `finish`, until the recording is dropped, or until it has ended by
/// itself.
fn until_over(stopped: &Receiver<()>, heard: &Heard) {
    while heard.ended().is_none()
        && stopped.recv_timeout(END_POLL) == Err(RecvTimeoutError::Timeout)
    {}
}

fn unavailable(error: cpal::Error) -> DictationError {
    /// E_ACCESSDENIED, which cpal hands on in its words only.
    const WINDOWS_DENIED: &str = "(os error -2147024891)";
    let detail = error.to_string();
    match error.kind() {
        cpal::ErrorKind::PermissionDenied => DictationError::MicrophoneNotAllowed,
        _ if detail.contains(WINDOWS_DENIED) => DictationError::MicrophoneNotAllowed,
        cpal::ErrorKind::DeviceNotAvailable => DictationError::MicrophoneMissing,
        _ => DictationError::MicrophoneUnavailable(detail),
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
            "unsupported sample format {other}"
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
            move |error| on_error.fail(error.to_string()),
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
    use super::*;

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
}
