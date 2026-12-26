use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};

use crate::{AudioSource, Captured, DictationError, Recording};

/// The system's default input device.
pub struct Microphone;

/// Nobody dictates this long in one breath; a recording left on stops
/// growing here instead of taking the machine's memory.
const LONGEST_RECORDING: Duration = Duration::from_secs(10 * 60);
/// A device that has not opened by now will not.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// Speech at an arm's length sits near a tenth of full scale: this puts it
/// in the upper half of a meter.
const LEVEL_GAIN: f32 = 6.0;

struct Heard {
    samples: Mutex<Vec<f32>>,
    most_samples: usize,
    level: AtomicU32,
    failure: Mutex<Option<String>>,
}

struct Format {
    channels: u16,
    sample_rate: u32,
}

impl AudioSource for Microphone {
    fn start(&mut self) -> Result<Box<dyn Recording>, DictationError> {
        let (opened, opening) = mpsc::channel();
        let (stop, stopped) = mpsc::channel::<()>();
        // The stream lives and dies on one thread: on some systems it may not
        // cross to another.
        let thread = std::thread::Builder::new()
            .name("dictation-microphone".into())
            .spawn(move || match open() {
                Ok((stream, heard, format)) => {
                    let _ = opened.send(Ok((heard, format)));
                    // Until `finish`, or the recording is dropped.
                    let _ = stopped.recv();
                    drop(stream);
                }
                Err(error) => {
                    let _ = opened.send(Err(error));
                }
            })
            .map_err(|error| DictationError::MicrophoneUnavailable(error.to_string()))?;
        let (heard, format) = opening.recv_timeout(OPEN_TIMEOUT).map_err(|_| {
            DictationError::MicrophoneUnavailable("the device did not open".into())
        })??;
        Ok(Box::new(MicrophoneRecording {
            heard,
            format,
            stop: Some(stop),
            thread: Some(thread),
        }))
    }
}

fn unavailable(error: cpal::Error) -> DictationError {
    DictationError::MicrophoneUnavailable(error.to_string())
}

fn open() -> Result<(cpal::Stream, Arc<Heard>, Format), DictationError> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or_else(|| DictationError::MicrophoneUnavailable("no input device".into()))?;
    let supported = device.default_input_config().map_err(unavailable)?;
    let format = Format {
        channels: supported.channels(),
        sample_rate: supported.sample_rate(),
    };
    let most_samples = LONGEST_RECORDING.as_secs() as usize
        * format.sample_rate as usize
        * usize::from(format.channels);
    let heard = Arc::new(Heard {
        samples: Mutex::new(Vec::new()),
        most_samples,
        level: AtomicU32::new(0),
        failure: Mutex::new(None),
    });
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let stream = match sample_format {
        SampleFormat::F32 => listen::<f32>(&device, config, &heard),
        SampleFormat::I16 => listen::<i16>(&device, config, &heard),
        SampleFormat::U16 => listen::<u16>(&device, config, &heard),
        SampleFormat::I32 => listen::<i32>(&device, config, &heard),
        SampleFormat::I8 => listen::<i8>(&device, config, &heard),
        SampleFormat::U8 => listen::<u8>(&device, config, &heard),
        other => Err(DictationError::MicrophoneUnavailable(format!(
            "unsupported sample format {other}"
        ))),
    }?;
    stream.play().map_err(unavailable)?;
    Ok((stream, heard, format))
}

fn listen<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    heard: &Arc<Heard>,
) -> Result<cpal::Stream, DictationError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let on_data = Arc::clone(heard);
    let on_error = Arc::clone(heard);
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| on_data.take(data),
            move |error| {
                on_error
                    .failure
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get_or_insert(error.to_string());
            },
            None,
        )
        .map_err(unavailable)
}

impl Heard {
    fn take<T>(&self, data: &[T])
    where
        T: SizedSample,
        f32: FromSample<T>,
    {
        if data.is_empty() {
            return;
        }
        let mut samples = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        let room = self.most_samples.saturating_sub(samples.len());
        let mut power = 0f32;
        for (index, sample) in data.iter().enumerate() {
            let value = f32::from_sample(*sample);
            power += value * value;
            if index < room {
                samples.push(value);
            }
        }
        let level = ((power / data.len() as f32).sqrt() * LEVEL_GAIN).min(1.0);
        self.level.store(level.to_bits(), Ordering::Relaxed);
    }
}

struct MicrophoneRecording {
    heard: Arc<Heard>,
    format: Format,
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
    fn level(&self) -> f32 {
        f32::from_bits(self.heard.level.load(Ordering::Relaxed))
    }

    fn finish(mut self: Box<Self>) -> Result<Captured, DictationError> {
        self.close();
        let samples =
            std::mem::take(&mut *self.heard.samples.lock().unwrap_or_else(|e| e.into_inner()));
        let failure = self
            .heard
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

impl Drop for MicrophoneRecording {
    fn drop(&mut self) {
        self.close();
    }
}
