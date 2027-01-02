//! Command lines read off the requests' threads.
//!
//! A read can wait in the kernel on the process it reads: Linux's
//! `/proc/<pid>/cmdline` waits while that process's memory map is locked, as
//! by a page fault on a stalled network mount. A read that has gone on past
//! `STUCK_AFTER` is stuck. The process shows its name until that read
//! returns, and a new reader takes over from the one left waiting. Reads
//! that are only slow, or queued behind other requests', are never stuck.
//! One reader serves the whole process, so at most `MAX_STUCK_READS` readers
//! are ever left waiting; past that no command line is read until one
//! returns.

use super::{Unread, bounded_process_command};
use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// How long one read may take before it is stuck.
const STUCK_AFTER: Duration = Duration::from_millis(500);
const MAX_STUCK_READS: usize = 16;

/// The reader of this process.
pub(super) static READER: LazyLock<CommandReader> = LazyLock::new(CommandReader::new);

/// Reads one process's command line, `None` when it can't be read.
pub(super) type ReadOne =
    Arc<dyn Fn(u32, &Unread) -> Option<(String, Option<crate::DureWait>)> + Send + Sync>;

/// One process's command, as read or as shown without its command line.
pub(super) struct Read {
    pub(super) pid: u32,
    pub(super) start_time: Option<u64>,
    pub(super) command: String,
    pub(super) wait: Option<crate::DureWait>,
    /// Shown by name because its read is stuck, not because it can't be read.
    pub(super) stuck: bool,
}

enum Progress {
    /// About to read: sent first, so that no read starts for a request that
    /// has stopped waiting.
    Reading,
    Read(Read),
    Done,
}

struct Batch {
    processes: Vec<(u32, Unread)>,
    progress: mpsc::Sender<Progress>,
}

pub(super) struct CommandReader {
    read_one: ReadOne,
    stuck_after: Duration,
    state: Arc<Mutex<ReaderState>>,
}

#[derive(Default)]
struct ReaderState {
    /// The reader new batches go to, by its number.
    current: Option<(u64, mpsc::Sender<Batch>)>,
    readers: u64,
    /// What each reader is reading now, and since when.
    reading: HashMap<u64, (u32, Option<u64>, Instant)>,
    /// Reads past `stuck_after` that have not returned, by reader.
    stuck: HashMap<u64, (u32, Option<u64>)>,
}

impl ReaderState {
    fn is_stuck_on(&self, pid: u32, start_time: Option<u64>) -> bool {
        self.stuck.values().any(|stuck| *stuck == (pid, start_time))
    }
}

impl CommandReader {
    fn new() -> Self {
        Self::with(
            Arc::new(|pid, unread: &Unread| unread.read_command_line(pid)),
            STUCK_AFTER,
        )
    }

    pub(super) fn with(read_one: ReadOne, stuck_after: Duration) -> Self {
        Self {
            read_one,
            stuck_after,
            state: Arc::default(),
        }
    }

    /// The commands of `processes` read by `deadline`. One left out is still
    /// unread.
    pub(super) fn read(&self, processes: Vec<(u32, Unread)>, deadline: Instant) -> Vec<Read> {
        let mut results = Vec::new();
        let mut to_read = Vec::new();
        let (reader, batches) = {
            let mut state = self.lock();
            for (pid, unread) in processes {
                if state.stuck.len() >= MAX_STUCK_READS || state.is_stuck_on(pid, unread.start_time)
                {
                    results.push(Read {
                        pid,
                        start_time: unread.start_time,
                        command: unread.shown_without_command_line(),
                        wait: None,
                        stuck: true,
                    });
                } else {
                    to_read.push((pid, unread));
                }
            }
            if to_read.is_empty() {
                return results;
            }
            if state.current.is_none() {
                state.readers += 1;
                let reader = state.readers;
                state.current = Some((reader, self.spawn_reader(reader)));
            }
            state.current.clone().expect("a reader was just set")
        };
        let (progress, updates) = mpsc::channel();
        if batches
            .send(Batch {
                processes: to_read,
                progress,
            })
            .is_err()
        {
            // It could not start: the next batch starts another.
            self.retire(reader);
            return results;
        }
        loop {
            // Often enough that a read is called stuck soon after it is.
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .min(self.stuck_after / 4);
            match updates.recv_timeout(wait) {
                Ok(Progress::Reading) => {}
                Ok(Progress::Read(read)) => results.push(read),
                Ok(Progress::Done) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    if self.mark_if_stuck(reader) || Instant::now() >= deadline {
                        break;
                    }
                }
            }
        }
        results
    }

    /// Whether `reader` has been on one read past `stuck_after`. Then that
    /// read is stuck and new batches go to a new reader.
    fn mark_if_stuck(&self, reader: u64) -> bool {
        let mut state = self.lock();
        let Some(&(pid, start_time, since)) = state.reading.get(&reader) else {
            return false;
        };
        if since.elapsed() < self.stuck_after {
            return false;
        }
        state.stuck.insert(reader, (pid, start_time));
        if state
            .current
            .as_ref()
            .is_some_and(|(current, _)| *current == reader)
        {
            state.current = None;
        }
        true
    }

    fn retire(&self, reader: u64) {
        let mut state = self.lock();
        if state
            .current
            .as_ref()
            .is_some_and(|(current, _)| *current == reader)
        {
            state.current = None;
        }
    }

    fn spawn_reader(&self, reader: u64) -> mpsc::Sender<Batch> {
        let (batches, incoming) = mpsc::channel::<Batch>();
        let read_one = Arc::clone(&self.read_one);
        let state = Arc::clone(&self.state);
        // A reader that can't start drops `incoming`, and the send fails.
        let _ = thread::Builder::new()
            .name("process-census-reader".into())
            .spawn(move || {
                // It ends once no request can send it another batch.
                for batch in incoming {
                    for (pid, unread) in batch.processes {
                        if batch.progress.send(Progress::Reading).is_err() {
                            break;
                        }
                        lock(&state)
                            .reading
                            .insert(reader, (pid, unread.start_time, Instant::now()));
                        let (command, wait) = read_one(pid, &unread).map_or_else(
                            || (unread.shown_without_command_line(), None),
                            |(command, wait)| (bounded_process_command(&command), wait),
                        );
                        {
                            let mut state = lock(&state);
                            state.reading.remove(&reader);
                            // A stuck read that returned holds a reader no
                            // more.
                            state.stuck.remove(&reader);
                        }
                        let read = Read {
                            pid,
                            start_time: unread.start_time,
                            command,
                            wait,
                            stuck: false,
                        };
                        if batch.progress.send(Progress::Read(read)).is_err() {
                            break;
                        }
                    }
                    let _ = batch.progress.send(Progress::Done);
                }
            });
        batches
    }

    fn lock(&self) -> MutexGuard<'_, ReaderState> {
        lock(&self.state)
    }
}

fn lock(state: &Mutex<ReaderState>) -> MutexGuard<'_, ReaderState> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
