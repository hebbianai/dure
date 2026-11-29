use super::{CatalogError, LENGTH_PREFIX_BYTES};
use crate::SshFrameReader;
use std::io::{self, Read};
use std::time::{Duration, Instant};

pub(super) fn read_document(
    reader: &mut impl Read,
    maximum: usize,
) -> Result<Option<Vec<u8>>, CatalogError> {
    let mut prefix = [0_u8; LENGTH_PREFIX_BYTES];
    let mut read = 0;
    while read < prefix.len() {
        match reader.read(&mut prefix[read..]) {
            Ok(0) if read == 0 => return Ok(None),
            Ok(0) => {
                return Err(CatalogError::Response(
                    "the gateway closed inside a catalog length prefix".into(),
                ));
            }
            Ok(count) => read += count,
            Err(error) => return Err(response_io(error)),
        }
    }
    let length = u32::from_be_bytes(prefix) as usize;
    if length == 0 || length > maximum {
        return Err(CatalogError::Response(format!(
            "the gateway declared a {length}-byte document outside the 1..={maximum} limit"
        )));
    }
    let mut payload = vec![0_u8; length];
    reader
        .read_exact(&mut payload)
        .map_err(|error| match error.kind() {
            io::ErrorKind::UnexpectedEof => {
                CatalogError::Response("the gateway closed inside a catalog document".into())
            }
            _ => response_io(error),
        })?;
    Ok(Some(payload))
}

/// Returns a complete answer immediately, or waits for the command's final
/// outcome when stdout ended without one. The reader owns the deadline.
pub(crate) fn read_answer(
    reader: &mut SshFrameReader,
    maximum: usize,
) -> Result<Option<Vec<u8>>, CatalogError> {
    if let Some(payload) = read_document(reader, maximum)? {
        return Ok(Some(payload));
    }
    let completion = reader.wait_for_completion().map_err(response_io)?;
    match completion.failure_detail() {
        Some(_) => Err(CatalogError::CommandFailed(completion)),
        None => Ok(None),
    }
}

/// Every document until stdout ends, at most `documents` of at most
/// `maximum` bytes each.
pub(super) fn read_documents(
    reader: &mut impl Read,
    maximum: usize,
    documents: usize,
) -> Result<Vec<Vec<u8>>, CatalogError> {
    let mut read = Vec::new();
    while let Some(payload) = read_document(reader, maximum)? {
        if read.len() == documents {
            return Err(CatalogError::Response(format!(
                "the gateway answered with more than {documents} documents"
            )));
        }
        read.push(payload);
    }
    Ok(read)
}

/// An answer of several documents that can be large, read until the command
/// ends. The reader's deadline covers its first bytes; after them it may take
/// as long as it keeps moving, each read within `idle`, so a slow link that
/// keeps delivering finishes instead of starting over.
pub(crate) fn read_answers_moving(
    reader: &mut SshFrameReader,
    maximum: usize,
    documents: usize,
    idle: Duration,
) -> Result<Vec<Vec<u8>>, CatalogError> {
    let read = read_documents(&mut Moving { reader, idle }, maximum, documents)?;
    let completion = reader.wait_for_completion().map_err(response_io)?;
    match completion.failure_detail() {
        Some(_) if read.is_empty() => Err(CatalogError::CommandFailed(completion)),
        Some(detail) => Err(CatalogError::Response(detail)),
        None => Ok(read),
    }
}

/// Moves the reader's deadline to `idle` past every read that delivered.
struct Moving<'a> {
    reader: &'a mut SshFrameReader,
    idle: Duration,
}

impl Read for Moving<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.reader.read(buffer)?;
        if read > 0 {
            self.reader
                .set_absolute_deadline(Instant::now().checked_add(self.idle));
        }
        Ok(read)
    }
}

/// Finishes a single-answer exchange after its response was consumed.
/// A failure here cannot prove that the already-answered operation never ran.
pub(crate) fn finish_answer(
    reader: &mut SshFrameReader,
    maximum: usize,
) -> Result<(), CatalogError> {
    if read_document(reader, maximum)?.is_some() {
        return Err(CatalogError::Response(
            "the gateway returned more than one response".into(),
        ));
    }
    let completion = reader.wait_for_completion().map_err(response_io)?;
    match completion.failure_detail() {
        Some(detail) => Err(CatalogError::Response(detail)),
        None => Ok(()),
    }
}

pub(super) fn response_io(error: io::Error) -> CatalogError {
    CatalogError::Response(format!("could not read the gateway response: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::ChannelEvent;
    use crate::harness::Harness;
    use std::thread;

    const ANSWER: &[u8] = b"\0\0\0\x02{}";
    const PATIENCE: Duration = Duration::from_secs(5);

    #[test]
    fn a_post_answer_exit_cannot_be_classified_as_a_command_that_never_ran() {
        let harness = Harness::new(vec![]);
        harness.send(ANSWER);
        harness
            .events
            .send(ChannelEvent::Diagnostic(
                b"fixture post-answer failure".to_vec(),
            ))
            .unwrap();
        harness.events.send(ChannelEvent::EndOfData).unwrap();
        harness.events.send(ChannelEvent::Exited(127)).unwrap();
        harness.events.send(ChannelEvent::Ended).unwrap();
        let error = harness
            .with_reader_within(PATIENCE, |reader| {
                reader.set_absolute_deadline(Some(Instant::now() + PATIENCE));
                assert_eq!(read_answer(reader, 1024).unwrap().unwrap(), b"{}");
                finish_answer(reader, 1024)
            })
            .unwrap_err();
        assert!(matches!(error, CatalogError::Response(_)));
        assert!(error.to_string().contains("fixture post-answer failure"));
        assert_eq!(
            crate::RemoteManagedStopError::from(error).code(),
            "hmux_remote_managed_stop_outcome_unknown"
        );
    }

    #[test]
    fn the_finisher_rejects_a_second_answer() {
        let harness = Harness::new(vec![]);
        harness.send(ANSWER);
        harness.send(ANSWER);
        let error = harness
            .with_reader_within(PATIENCE, |reader| {
                read_answer(reader, 1024).unwrap().unwrap();
                finish_answer(reader, 1024)
            })
            .unwrap_err();
        assert!(error.to_string().contains("more than one response"));
    }

    /// One document of `length` bytes, length prefix included.
    fn document(length: u8) -> Vec<u8> {
        [&[0, 0, 0, length][..], &vec![b'x'; usize::from(length)][..]].concat()
    }

    /// Feed `pieces` to the channel `gap` apart, then end the command.
    fn feed(harness: &Harness, pieces: Vec<Vec<u8>>, gap: Duration) -> thread::JoinHandle<()> {
        let events = harness.events.clone();
        thread::spawn(move || {
            for piece in pieces {
                events.send(ChannelEvent::Data(piece)).unwrap();
                thread::sleep(gap);
            }
            events.send(ChannelEvent::EndOfData).unwrap();
            events.send(ChannelEvent::Exited(0)).unwrap();
            events.send(ChannelEvent::Ended).unwrap();
        })
    }

    /// An answer that keeps moving finishes however long it takes in all,
    /// past the deadline its first bytes had to meet.
    #[test]
    fn an_answer_that_keeps_moving_outlasts_its_first_byte_deadline() {
        let harness = Harness::new(vec![]);
        let bytes = [document(64), document(32)].concat();
        // Sixteen pieces 100 ms apart: well past the 300 ms for the first.
        let pieces = bytes
            .chunks(bytes.len().div_ceil(16))
            .map(<[u8]>::to_vec)
            .collect();
        let feeder = feed(&harness, pieces, Duration::from_millis(100));
        let read = harness
            .with_reader_within(PATIENCE, |reader| {
                reader.set_absolute_deadline(Some(Instant::now() + Duration::from_millis(300)));
                read_answers_moving(reader, 1024, 2, Duration::from_millis(400))
            })
            .expect("a moving answer is read whole");
        feeder.join().unwrap();
        assert_eq!(read, [vec![b'x'; 64], vec![b'x'; 32]]);
    }

    #[test]
    fn an_answer_that_stops_moving_is_not_waited_for() {
        let harness = Harness::new(vec![]);
        let bytes = document(64);
        let pieces = vec![bytes[..20].to_vec(), bytes[20..].to_vec()];
        let feeder = feed(&harness, pieces, Duration::from_millis(1_500));
        let error = harness
            .with_reader_within(PATIENCE, |reader| {
                reader.set_absolute_deadline(Some(Instant::now() + Duration::from_secs(5)));
                read_answers_moving(reader, 1024, 1, Duration::from_millis(300))
            })
            .expect_err("a stalled answer times out");
        feeder.join().unwrap();
        assert!(matches!(error, CatalogError::Response(_)), "{error}");
    }

    #[test]
    fn more_documents_than_asked_for_or_none_are_not_an_answer() {
        let harness = Harness::new(vec![]);
        let feeder = feed(
            &harness,
            vec![document(4), document(4), document(4)],
            Duration::ZERO,
        );
        let error = harness
            .with_reader_within(PATIENCE, |reader| {
                read_answers_moving(reader, 1024, 2, Duration::from_secs(1))
            })
            .expect_err("three documents for two places");
        feeder.join().unwrap();
        assert!(
            error.to_string().contains("more than 2 documents"),
            "{error}"
        );

        // A command that failed before answering is named as one.
        let harness = Harness::new(vec![]);
        harness
            .events
            .send(ChannelEvent::Diagnostic(b"hmux: not found".to_vec()))
            .unwrap();
        harness.events.send(ChannelEvent::EndOfData).unwrap();
        harness.events.send(ChannelEvent::Exited(127)).unwrap();
        harness.events.send(ChannelEvent::Ended).unwrap();
        let error = harness
            .with_reader_within(PATIENCE, |reader| {
                read_answers_moving(reader, 1024, 2, Duration::from_secs(1))
            })
            .expect_err("no answer");
        assert!(matches!(error, CatalogError::CommandFailed(_)), "{error}");
    }

    #[test]
    fn a_successful_answer_ignores_profile_stderr() {
        let harness = Harness::new(vec![]);
        harness.send(ANSWER);
        harness
            .events
            .send(ChannelEvent::Diagnostic(b"login profile notice".to_vec()))
            .unwrap();
        harness.events.send(ChannelEvent::EndOfData).unwrap();
        harness.events.send(ChannelEvent::Exited(0)).unwrap();
        harness.events.send(ChannelEvent::Ended).unwrap();
        harness
            .with_reader_within(PATIENCE, |reader| {
                read_answer(reader, 1024).unwrap().unwrap();
                finish_answer(reader, 1024)
            })
            .unwrap();
    }
}
