use std::io;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use super::wire::{Hearer, Key, Said};
use crate::heard::Heard;
use crate::{Captured, DictationError, Listener, Meter, Recording};

/// How long the person may take to answer the system's question.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(2 * 60);
/// An open microphone gives sound many times a second. A helper that has been
/// silent for this long has stopped.
const SOUND_TIMEOUT: Duration = Duration::from_secs(2);

/// A recording that the helper at the other end of a socket makes. Closing
/// Dure's side, also by Dure ending, ends the helper and its microphone.
struct HelperRecording {
    stream: UnixStream,
    heard: Arc<Heard>,
    reader: Option<JoinHandle<()>>,
}

fn stopped(error: io::Error) -> DictationError {
    DictationError::MicrophoneUnavailable(format!("the microphone's helper: {error}"))
}

/// Waits until the helper has opened the microphone, then follows its sound.
pub fn follow(stream: UnixStream, key: &Key) -> Result<Box<dyn Recording>, DictationError> {
    stream
        .set_read_timeout(Some(ANSWER_TIMEOUT))
        .map_err(stopped)?;
    let mut from = Hearer::new(stream.try_clone().map_err(stopped)?, key);
    let format = match from.hear().map_err(stopped)? {
        Some(Said::Opened(format)) => format,
        Some(Said::NotAllowed) => return Err(DictationError::MicrophoneNotAllowed),
        Some(Said::NoMicrophone) => return Err(DictationError::MicrophoneMissing),
        Some(Said::Failed(detail)) => return Err(DictationError::MicrophoneUnavailable(detail)),
        Some(Said::Sound(_)) | None => {
            return Err(stopped(io::ErrorKind::UnexpectedEof.into()));
        }
    };
    stream
        .set_read_timeout(Some(SOUND_TIMEOUT))
        .map_err(stopped)?;
    let heard = Arc::new(Heard::new(format));
    let ends = stream.try_clone().map_err(stopped)?;
    let reader = std::thread::Builder::new()
        .name("dictation-helper".into())
        .spawn({
            let heard = Arc::clone(&heard);
            move || {
                while heard.ended().is_none() {
                    match from.hear() {
                        Ok(Some(Said::Sound(samples))) => heard.hear(&samples),
                        Ok(Some(Said::Failed(detail))) => heard.fail(detail),
                        Ok(_) => heard.fail("the helper ended".into()),
                        Err(error) => heard.fail(error.to_string()),
                    }
                }
                // The helper closes the microphone and ends, whether or not
                // anybody asks for what was heard.
                let _ = ends.shutdown(Shutdown::Both);
            }
        })
        .map_err(stopped)?;
    Ok(Box::new(HelperRecording {
        stream,
        heard,
        reader: Some(reader),
    }))
}

impl HelperRecording {
    fn close(&mut self, how: Shutdown) {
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
    use std::io::Read;

    use super::*;
    use crate::Format;
    use crate::helper::wire::Teller;

    const KEY: Key = [7; 32];
    const FORMAT: Format = Format {
        channels: 1,
        sample_rate: 16_000,
    };

    #[test]
    fn everything_the_helper_sends_before_it_ends_is_heard() {
        let (dure, mut helper) = UnixStream::pair().unwrap();
        let helper = std::thread::spawn(move || {
            let mut teller = Teller::new(helper.try_clone().unwrap(), &KEY);
            teller.tell(&Said::Opened(FORMAT)).unwrap();
            teller.tell(&Said::Sound(vec![0.5; 4])).unwrap();
            // Dure closes its side; what was on its way still arrives.
            assert_eq!(helper.read(&mut [0u8; 1]).unwrap(), 0);
            teller.tell(&Said::Sound(vec![0.25; 2])).unwrap();
        });
        let captured = follow(dure, &KEY).unwrap().finish().unwrap();
        helper.join().unwrap();
        assert_eq!(captured.samples, [0.5, 0.5, 0.5, 0.5, 0.25, 0.25]);
        assert_eq!((captured.channels, captured.sample_rate), (1, 16_000));
    }

    #[test]
    fn the_longest_recording_ends_the_helper_and_keeps_its_sound() {
        let (dure, mut helper) = UnixStream::pair().unwrap();
        helper
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut teller = Teller::new(helper.try_clone().unwrap(), &KEY);
        let format = Format {
            channels: 1,
            sample_rate: 10,
        };
        teller.tell(&Said::Opened(format)).unwrap();
        let recording = follow(dure, &KEY).unwrap();
        teller.tell(&Said::Sound(vec![0.5; 6_000])).unwrap();
        // Nobody has finished or dropped the recording.
        assert_eq!(helper.read(&mut [0u8; 1]).unwrap(), 0);
        assert_eq!(recording.meter().ended(), Some(crate::Ended::Full));
        assert_eq!(recording.finish().unwrap().samples.len(), 6_000);
    }

    #[test]
    fn a_dropped_recording_ends_the_helper() {
        let (dure, mut helper) = UnixStream::pair().unwrap();
        Teller::new(&helper, &KEY)
            .tell(&Said::Opened(FORMAT))
            .unwrap();
        drop(follow(dure, &KEY).unwrap());
        assert_eq!(helper.read(&mut [0u8; 1]).unwrap(), 0);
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
}
