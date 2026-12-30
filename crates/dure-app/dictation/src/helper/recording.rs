use std::io;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use super::wire::{Hearer, Key, Said};
use crate::heard::Heard;
use crate::{Captured, DictationError, DictationFault, FaultSink, Listener, Meter, Recording};

/// How long the person may take to answer the system's question.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// A helper that exits or crashes closes its socket at once (EOF), and an
/// unplugged device reports `DeviceNotAvailable`. This timeout only guards
/// against a genuinely hung helper, so it matches the other 10 s liveness
/// bounds and rides out brief overload stalls or Bluetooth route switches
/// (typically 2–4 s on macOS).
const SOUND_TIMEOUT: Duration = Duration::from_secs(10);

/// A recording that the helper at the other end of a socket makes. Closing
/// Dure's side, also by Dure ending, ends the helper and its microphone.
struct HelperRecording {
    stream: UnixStream,
    heard: Arc<Heard>,
    closing: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
}

fn stopped(error: io::Error) -> DictationError {
    let fault = match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => DictationFault::SoundTimeout,
        io::ErrorKind::UnexpectedEof => DictationFault::HelperEnded,
        _ => DictationFault::HelperIo,
    };
    DictationError::MicrophoneUnavailable(format!(
        "{}: the microphone's helper: {error}",
        fault.code()
    ))
}

/// Waits until the helper has opened the microphone, then follows its sound.
pub fn follow(stream: UnixStream, key: &Key) -> Result<Box<dyn Recording>, DictationError> {
    follow_with_fault_sink(stream, key, None)
}

/// Same as [`follow`], forwarding any classified stream/helper fault to `on_fault`.
pub fn follow_with_fault_sink(
    stream: UnixStream,
    key: &Key,
    on_fault: Option<FaultSink>,
) -> Result<Box<dyn Recording>, DictationError> {
    try_follow(stream, key, on_fault)?.ok_or_else(|| stopped(io::ErrorKind::UnexpectedEof.into()))
}

/// No first message means the peer left, including when it rejected the
/// socket's identity. A response, even a refusal, belongs to this turn.
pub(super) fn try_follow(
    stream: UnixStream,
    key: &Key,
    on_fault: Option<FaultSink>,
) -> Result<Option<Box<dyn Recording>>, DictationError> {
    stream
        .set_read_timeout(Some(ANSWER_TIMEOUT))
        .map_err(stopped)?;
    let mut from = Hearer::new(stream.try_clone().map_err(stopped)?, key);
    let initial = loop {
        match from.hear() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            other => break other,
        }
    };
    let format = match initial.map_err(stopped)? {
        Some(Said::Opened(format)) => format,
        Some(Said::NotAllowed) => return Err(DictationError::MicrophoneNotAllowed),
        Some(Said::NoMicrophone) => return Err(DictationError::MicrophoneMissing),
        Some(Said::Failed(detail)) => return Err(DictationError::MicrophoneUnavailable(detail)),
        None => return Ok(None),
        Some(Said::Sound(_)) => {
            return Err(stopped(io::ErrorKind::UnexpectedEof.into()));
        }
    };
    stream
        .set_read_timeout(Some(SOUND_TIMEOUT))
        .map_err(stopped)?;
    let heard = Arc::new(Heard::with_fault_sink(format, on_fault));
    let closing = Arc::new(AtomicBool::new(false));
    let ends = stream.try_clone().map_err(stopped)?;
    let reader = std::thread::Builder::new()
        .name("dictation-helper".into())
        .spawn({
            let heard = Arc::clone(&heard);
            let closing = Arc::clone(&closing);
            move || {
                while heard.ended().is_none() {
                    match from.hear() {
                        Ok(Some(Said::Sound(samples))) => heard.hear(&samples),
                        Ok(Some(Said::Failed(detail))) => heard.fail(detail),
                        Ok(None) if closing.load(Ordering::Acquire) => break,
                        Ok(_) => heard.fail(format!(
                            "{}: the helper ended",
                            DictationFault::HelperEnded.code()
                        )),
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) if closing.load(Ordering::Acquire) => break,
                        Err(error)
                            if matches!(
                                error.kind(),
                                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                            ) =>
                        {
                            heard.fail(format!("{}: {error}", DictationFault::SoundTimeout.code()));
                        }
                        Err(error) => {
                            heard.fail(format!("{}: {error}", DictationFault::HelperIo.code()));
                        }
                    }
                    heard.flush_faults();
                }
                heard.flush_faults();
                // The helper closes the microphone and ends, whether or not
                // anybody asks for what was heard.
                let _ = ends.shutdown(Shutdown::Both);
            }
        })
        .map_err(stopped)?;
    let recording = HelperRecording {
        stream,
        heard,
        closing,
        reader: Some(reader),
    };
    recording.heard.wait_for_input(SOUND_TIMEOUT)?;
    Ok(Some(Box::new(recording)))
}

impl HelperRecording {
    fn close(&mut self, how: Shutdown) {
        self.closing.store(true, Ordering::Release);
        let _ = self.stream.shutdown(how);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Recording for HelperRecording {
    fn meter(&self) -> Arc<dyn Meter> {
        self.heard.clone()
    }

    fn drain(&self) -> Option<Captured> {
        self.heard.pending()
    }

    fn finish(mut self: Box<Self>) -> Result<Captured, DictationError> {
        // The helper closes the microphone, sends what is still on its way
        // and ends.
        self.close(Shutdown::Write);
        self.heard.take()
    }
}

impl Drop for HelperRecording {
    fn drop(&mut self) {
        self.close(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Format;
    use crate::helper::wire::{Teller, closes};

    const KEY: Key = [7; 32];
    /// Enough for a busy Mac: a helper that Dure never ends fails the test
    /// instead of hanging it.
    const ENDS_WITHIN: Option<Duration> = Some(Duration::from_secs(10));
    const FORMAT: Format = Format {
        channels: 1,
        sample_rate: 16_000,
    };

    #[test]
    fn opening_waits_for_samples_and_keeps_the_first_buffer_even_in_silence() {
        let (dure, helper) = UnixStream::pair().unwrap();
        let mut teller = Teller::new(&helper, &KEY);
        teller.tell(&Said::Opened(FORMAT)).unwrap();
        teller.tell(&Said::Sound(Vec::new())).unwrap();
        let (ready, result) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let _ = ready.send(follow(dure, &KEY));
        });
        assert!(matches!(
            result.recv_timeout(Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        teller.tell(&Said::Sound(vec![0.0; 80])).unwrap();
        let recording = result
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert_eq!(recording.drain().unwrap().samples, [0.0; 80]);
        drop(recording);
        reader.join().unwrap();
    }

    #[test]
    fn a_first_word_in_the_opening_buffer_is_ready_for_the_first_live_read() {
        let (dure, helper) = UnixStream::pair().unwrap();
        let mut teller = Teller::new(&helper, &KEY);
        teller.tell(&Said::Opened(FORMAT)).unwrap();
        // Nobody reads yet, and macOS holds 8 KiB for a socket.
        teller.tell(&Said::Sound(vec![0.002; 1600])).unwrap();
        let recording = follow(dure, &KEY).unwrap();
        assert_eq!(recording.drain().unwrap().samples, [0.002; 1600]);
        assert!(recording.drain().is_none());
    }

    #[test]
    fn everything_the_helper_sends_before_it_ends_is_heard() {
        let (dure, helper) = UnixStream::pair().unwrap();
        let helper = std::thread::spawn(move || {
            let mut teller = Teller::new(helper.try_clone().unwrap(), &KEY);
            teller.tell(&Said::Opened(FORMAT)).unwrap();
            teller.tell(&Said::Sound(vec![0.5; 4])).unwrap();
            // Dure closes its side; what was on its way still arrives.
            assert!(closes(&helper, ENDS_WITHIN));
            teller.tell(&Said::Sound(vec![0.25; 2])).unwrap();
        });
        let captured = follow(dure, &KEY).unwrap().finish().unwrap();
        helper.join().unwrap();
        assert_eq!(captured.samples, [0.5, 0.5, 0.5, 0.5, 0.25, 0.25]);
        assert_eq!((captured.channels, captured.sample_rate), (1, 16_000));
    }

    #[test]
    fn the_longest_recording_ends_the_helper_and_keeps_its_sound() {
        let (dure, helper) = UnixStream::pair().unwrap();
        let mut teller = Teller::new(helper.try_clone().unwrap(), &KEY);
        let format = Format {
            channels: 1,
            sample_rate: 2,
        };
        teller.tell(&Said::Opened(format)).unwrap();
        // Ten minutes, in less than the 8 KiB macOS holds for a socket that
        // nobody reads yet.
        teller.tell(&Said::Sound(vec![0.5; 1_200])).unwrap();
        let recording = follow(dure, &KEY).unwrap();
        // Nobody has finished or dropped the recording.
        assert!(closes(&helper, ENDS_WITHIN));
        assert_eq!(recording.meter().ended(), Some(crate::Ended::Full));
        assert_eq!(recording.finish().unwrap().samples.len(), 1_200);
    }

    #[test]
    fn a_dropped_recording_ends_the_helper() {
        let (dure, helper) = UnixStream::pair().unwrap();
        let mut teller = Teller::new(&helper, &KEY);
        teller.tell(&Said::Opened(FORMAT)).unwrap();
        teller.tell(&Said::Sound(vec![0.0; 4])).unwrap();
        drop(follow(dure, &KEY).unwrap());
        assert!(closes(&helper, ENDS_WITHIN));
    }

    #[test]
    fn a_no_from_the_person_a_missing_microphone_and_an_ended_helper_are_told_apart() {
        let (dure, helper) = UnixStream::pair().unwrap();
        Teller::new(&helper, &KEY).tell(&Said::NotAllowed).unwrap();
        assert_eq!(
            follow(dure, &KEY).err(),
            Some(DictationError::MicrophoneNotAllowed)
        );
        let (dure, helper) = UnixStream::pair().unwrap();
        Teller::new(&helper, &KEY)
            .tell(&Said::NoMicrophone)
            .unwrap();
        assert_eq!(
            follow(dure, &KEY).err(),
            Some(DictationError::MicrophoneMissing)
        );
        let (dure, helper) = UnixStream::pair().unwrap();
        drop(helper);
        assert!(matches!(
            follow(dure, &KEY).err(),
            Some(DictationError::MicrophoneUnavailable(_))
        ));
    }

    #[test]
    fn a_helper_failure_keeps_what_was_heard_before_it_and_reports_its_fault_kind() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let (dure, helper) = UnixStream::pair().unwrap();
        let mut teller = Teller::new(&helper, &KEY);
        teller.tell(&Said::Opened(FORMAT)).unwrap();
        teller.tell(&Said::Sound(vec![0.4, -0.4])).unwrap();
        teller
            .tell(&Said::Failed("device_not_available: unplugged".into()))
            .unwrap();
        let recording = follow_with_fault_sink(
            dure,
            &KEY,
            Some(Arc::new(move |fault, count| {
                sink.lock().unwrap().push((fault, count))
            })),
        )
        .unwrap();
        let captured = recording.finish().unwrap();
        assert_eq!(captured.samples, [0.4, -0.4]);
        assert_eq!(
            *seen.lock().unwrap(),
            vec![(DictationFault::DeviceNotAvailable, 1)]
        );
    }

    #[test]
    fn a_helper_failure_with_no_sound_fails_with_recording_failed_and_its_fault_kind() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let (dure, helper) = UnixStream::pair().unwrap();
        let mut teller = Teller::new(&helper, &KEY);
        teller.tell(&Said::Opened(FORMAT)).unwrap();
        teller
            .tell(&Said::Failed("stream_invalidated: route reset".into()))
            .unwrap();
        let error = follow_with_fault_sink(
            dure,
            &KEY,
            Some(Arc::new(move |fault, count| {
                sink.lock().unwrap().push((fault, count))
            })),
        )
        .err()
        .unwrap();
        assert_eq!(error.code(), "recording_failed");
        assert_eq!(
            DictationFault::from_error(&error),
            Some(DictationFault::StreamInvalidated)
        );
        assert_eq!(
            *seen.lock().unwrap(),
            vec![(DictationFault::StreamInvalidated, 1)]
        );
    }

    #[test]
    fn normal_finish_and_drop_record_no_faults() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let (dure, helper) = UnixStream::pair().unwrap();
        let worker = std::thread::spawn(move || {
            let mut teller = Teller::new(helper.try_clone().unwrap(), &KEY);
            teller.tell(&Said::Opened(FORMAT)).unwrap();
            teller.tell(&Said::Sound(vec![0.5; 4])).unwrap();
            assert!(closes(&helper, ENDS_WITHIN));
        });
        let recording = follow_with_fault_sink(
            dure,
            &KEY,
            Some(Arc::new(move |fault, count| {
                sink.lock().unwrap().push((fault, count))
            })),
        )
        .unwrap();
        assert_eq!(recording.finish().unwrap().samples.len(), 4);
        worker.join().unwrap();
        assert!(seen.lock().unwrap().is_empty());

        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let (dure, helper) = UnixStream::pair().unwrap();
        let mut teller = Teller::new(&helper, &KEY);
        teller.tell(&Said::Opened(FORMAT)).unwrap();
        teller.tell(&Said::Sound(vec![0.0; 4])).unwrap();
        drop(
            follow_with_fault_sink(
                dure,
                &KEY,
                Some(Arc::new(move |fault, count| {
                    sink.lock().unwrap().push((fault, count))
                })),
            )
            .unwrap(),
        );
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn sound_timeout_gives_headroom_beyond_two_seconds() {
        assert_eq!(SOUND_TIMEOUT, Duration::from_secs(10));
    }
}
