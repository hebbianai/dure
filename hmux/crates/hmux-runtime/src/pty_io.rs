use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};

use hmux_local_platform::transport::TransportInterrupt;
use hmux_local_platform::transport::fd::SelfPipe;

const MAX_PENDING_REPLIES: usize = 64 * 1024;
/// What one PTY read takes at most.
const READ_BUFFER_BYTES: usize = 64 * 1024;

/// The short PTY I/O critical section: nonblocking reads and writes, and
/// read/ingest vs resize ordering. Whoever holds it can apply the output the
/// provider already wrote before deciding on input. Whole input frames are
/// serialized separately so readiness waits never prevent provider output
/// drainage or Host observation.
pub(super) struct PtyIo {
    reader: Box<dyn Read + Send>,
    read_buffer: Box<[u8]>,
    writer: Box<dyn Write + Send>,
    replies: VecDeque<u8>,
}

impl PtyIo {
    pub(super) fn new(reader: Box<dyn Read + Send>, writer: Box<dyn Write + Send>) -> Self {
        Self {
            reader,
            read_buffer: vec![0; READ_BUFFER_BYTES].into_boxed_slice(),
            writer,
            replies: VecDeque::new(),
        }
    }

    /// One nonblocking read of provider output, into the one buffer every
    /// reader shares under this lock: the PTY is nonblocking, so nothing
    /// written yet reads as `WouldBlock`, and the PTY's end reads as empty.
    pub(super) fn read_output(&mut self) -> io::Result<&[u8]> {
        let count = self.reader.read(&mut self.read_buffer)?;
        Ok(&self.read_buffer[..count])
    }

    pub(super) fn write_input(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.writer.write(bytes)
    }

    pub(super) fn has_replies(&self) -> bool {
        !self.replies.is_empty()
    }

    pub(super) fn enqueue_replies(&mut self, bytes: &[u8]) -> bool {
        if self.replies.len().saturating_add(bytes.len()) > MAX_PENDING_REPLIES {
            return false;
        }
        self.replies.extend(bytes);
        true
    }

    /// Called only with whole-frame serialization ownership. Never waits for
    /// POLLOUT: the output reader must be able to drain a query burst even when
    /// the provider will not read any answers until it finishes writing.
    pub(super) fn flush_replies(&mut self) -> io::Result<bool> {
        while !self.replies.is_empty() {
            let (first, _) = self.replies.as_slices();
            match self.writer.write(first) {
                Ok(0) => {
                    self.replies.clear();
                    return Err(io::ErrorKind::WriteZero.into());
                }
                Ok(count) if count <= first.len() => {
                    self.replies.drain(..count);
                }
                Ok(_) => {
                    self.replies.clear();
                    return Err(io::ErrorKind::InvalidData.into());
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                    ) =>
                {
                    return Ok(false);
                }
                Err(error) => {
                    self.replies.clear();
                    return Err(error);
                }
            }
        }
        Ok(true)
    }
}

/// Serializes whole input frames and wakes the output loop when one ends.
/// The output loop, which otherwise sleeps in `poll` until the provider
/// writes, writes terminal replies only while no frame runs, and a frame can
/// leave replies behind: the ones generated while it ran, or the part of its
/// own flush the PTY did not take.
pub(super) struct InputSerial {
    frames: Mutex<()>,
    output_wake: Arc<SelfPipe>,
}

/// One input frame, or another hold on input outside the output loop.
pub(super) struct InputFrame<'a> {
    frame: Option<MutexGuard<'a, ()>>,
    output_wake: &'a SelfPipe,
}

impl Drop for InputFrame<'_> {
    fn drop(&mut self) {
        // Free the frame before the wake, so the woken loop can take it.
        drop(self.frame.take());
        self.output_wake.interrupt();
    }
}

impl InputSerial {
    pub(super) fn new() -> io::Result<Self> {
        Ok(Self {
            frames: Mutex::new(()),
            output_wake: SelfPipe::new()?,
        })
    }

    pub(super) fn lock(&self, operation: &str) -> InputFrame<'_> {
        self.frame(super::lock_pty_writer_preserving_liveness(
            &self.frames,
            operation,
        ))
    }

    pub(super) fn try_lock(&self) -> Option<InputFrame<'_>> {
        try_lock_input(&self.frames).map(|frame| self.frame(frame))
    }

    /// The output loop's own hold, whose end has nobody to wake.
    pub(super) fn try_lock_for_output(&self) -> Option<MutexGuard<'_, ()>> {
        try_lock_input(&self.frames)
    }

    /// What the output loop polls beside the PTY.
    pub(super) fn output_wake(&self) -> &SelfPipe {
        &self.output_wake
    }

    fn frame<'a>(&'a self, frame: MutexGuard<'a, ()>) -> InputFrame<'a> {
        InputFrame {
            frame: Some(frame),
            output_wake: &self.output_wake,
        }
    }
}

fn try_lock_input(mutex: &Mutex<()>) -> Option<MutexGuard<'_, ()>> {
    match mutex.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::WouldBlock) => None,
        Err(TryLockError::Poisoned(poisoned)) => {
            mutex.clear_poison();
            super::runtime_log(
                "recovering state-free PTY input serialization after worker failure",
            );
            Some(poisoned.into_inner())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct BudgetWriter {
        budget: Arc<AtomicUsize>,
        written: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for BudgetWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let count = bytes.len().min(self.budget.load(Ordering::Acquire));
            if count == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.budget.fetch_sub(count, Ordering::AcqRel);
            self.written
                .lock()
                .unwrap()
                .extend_from_slice(&bytes[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn replies_keep_their_unwritten_suffix_and_precede_later_input() {
        let budget = Arc::new(AtomicUsize::new(3));
        let written = Arc::new(Mutex::new(Vec::new()));
        let mut io = PtyIo::new(Box::new(io::empty()), Box::new(BudgetWriter {
            budget: budget.clone(),
            written: written.clone(),
        }));
        assert!(io.enqueue_replies(b"reply-one"));
        assert!(!io.flush_replies().unwrap());
        assert_eq!(*written.lock().unwrap(), b"rep");
        assert!(io.has_replies());
        assert!(io.enqueue_replies(b"reply-two"));
        budget.store(100, Ordering::Release);
        assert!(io.flush_replies().unwrap());
        assert!(!io.has_replies());
        io.write_input(b"user").unwrap();
        assert_eq!(*written.lock().unwrap(), b"reply-onereply-twouser");
    }

    #[test]
    fn pending_reply_budget_refuses_a_whole_batch_without_losing_prior_replies() {
        let budget = Arc::new(AtomicUsize::new(0));
        let written = Arc::new(Mutex::new(Vec::new()));
        let mut io = PtyIo::new(Box::new(io::empty()), Box::new(BudgetWriter {
            budget: budget.clone(),
            written: written.clone(),
        }));
        let first = vec![b'x'; MAX_PENDING_REPLIES];
        assert!(io.enqueue_replies(&first));
        assert!(!io.enqueue_replies(b"overflow"));
        assert!(!io.flush_replies().unwrap());
        budget.store(MAX_PENDING_REPLIES, Ordering::Release);
        assert!(io.flush_replies().unwrap());
        assert_eq!(*written.lock().unwrap(), first);
    }

    fn raised(wake: &SelfPipe, timeout_ms: libc::c_int) -> bool {
        let mut descriptor = libc::pollfd {
            fd: wake.read_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: descriptor points to one initialized pollfd for the call.
        let ready = unsafe { libc::poll(&mut descriptor, 1, timeout_ms) };
        assert!(ready >= 0, "poll the output wake");
        ready > 0
    }

    #[test]
    fn every_end_of_input_outside_the_output_loop_wakes_it() {
        let serial = InputSerial::new().unwrap();

        drop(serial.lock("test frame"));
        assert!(raised(serial.output_wake(), 0));
        serial.output_wake().clear();

        drop(serial.try_lock().expect("a free serial admits a frame"));
        assert!(raised(serial.output_wake(), 0));
        serial.output_wake().clear();

        drop(serial.try_lock_for_output());
        assert!(
            !raised(serial.output_wake(), 0),
            "the output loop's own hold must not wake it"
        );
    }

    #[test]
    fn a_frame_end_wakes_an_output_loop_polling_for_it_to_a_free_input_lock() {
        let serial = Arc::new(InputSerial::new().unwrap());
        let frame = serial.lock("test frame");
        let output_loop = {
            let serial = Arc::clone(&serial);
            std::thread::spawn(move || {
                let woken = raised(serial.output_wake(), 5_000);
                serial.output_wake().clear();
                woken && serial.try_lock_for_output().is_some()
            })
        };

        drop(frame);

        assert!(
            output_loop.join().unwrap(),
            "the polling loop was not woken to a free input lock"
        );
    }
}
