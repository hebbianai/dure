//! Command lines read off the requests' threads.
//!
//! A read can wait in the kernel on the process it reads: Linux's
//! `/proc/<pid>/cmdline` waits while that process's memory map is locked, as
//! by a page fault on a stalled network mount. A request then waits at most
//! its budget. The process it waited on is shown by its name from then on,
//! and a new reader takes over from the one left waiting. Past
//! `MAX_STUCK_READERS` readers left waiting, no command line is read at all.

use super::Unread;
use std::collections::HashSet;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// How long one batch of reads may take. `ps` had a second for a whole census.
const READ_BUDGET: Duration = Duration::from_millis(500);
const MAX_STUCK_READERS: usize = 16;

/// Reads one process's command line, `None` when it can't be read.
pub(super) type ReadOne = Arc<dyn Fn(u32, &Unread) -> Option<String> + Send + Sync>;

/// One process's command, as read or as shown without its command line.
pub(super) struct Read {
    pub(super) pid: u32,
    pub(super) start_time: Option<u64>,
    pub(super) command: String,
}

enum Progress {
    Reading(u32, Option<u64>),
    Read(Read),
    Done,
}

struct Batch {
    processes: Vec<(u32, Unread)>,
    progress: mpsc::Sender<Progress>,
}

pub(super) struct CommandReader {
    read_one: ReadOne,
    budget: Duration,
    state: Mutex<ReaderState>,
}

#[derive(Default)]
struct ReaderState {
    batches: Option<mpsc::Sender<Batch>>,
    /// Processes a reader was left waiting on.
    stuck: HashSet<(u32, Option<u64>)>,
}

impl CommandReader {
    pub(super) fn new() -> Self {
        Self::with(
            Arc::new(|pid, unread: &Unread| unread.read_command_line(pid)),
            READ_BUDGET,
        )
    }

    pub(super) fn with(read_one: ReadOne, budget: Duration) -> Self {
        Self {
            read_one,
            budget,
            state: Mutex::default(),
        }
    }

    /// The commands of `processes` that were read within the budget. One left
    /// out is still unread, for the next batch.
    pub(super) fn read(&self, processes: Vec<(u32, Unread)>) -> Vec<Read> {
        let mut results = Vec::new();
        let mut to_read = Vec::new();
        let batches = {
            let mut state = self.lock();
            for (pid, unread) in processes {
                if state.stuck.len() >= MAX_STUCK_READERS
                    || state.stuck.contains(&(pid, unread.start_time))
                {
                    results.push(Read {
                        pid,
                        start_time: unread.start_time,
                        command: unread.shown_without_command_line(),
                    });
                } else {
                    to_read.push((pid, unread));
                }
            }
            if to_read.is_empty() {
                return results;
            }
            state
                .batches
                .get_or_insert_with(|| self.spawn_reader())
                .clone()
        };
        let (progress, updates) = mpsc::channel();
        if batches
            .send(Batch {
                processes: to_read,
                progress,
            })
            .is_err()
        {
            // The reader could not start or has ended: the next batch starts
            // another.
            self.lock().batches = None;
            return results;
        }
        let deadline = Instant::now() + self.budget;
        let mut reading = None;
        loop {
            match updates.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Progress::Reading(pid, start_time)) => reading = Some((pid, start_time)),
                Ok(Progress::Read(read)) => {
                    reading = None;
                    results.push(read);
                }
                Ok(Progress::Done) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    let mut state = self.lock();
                    state.batches = None;
                    if let Some(process) = reading {
                        state.stuck.insert(process);
                    }
                    break;
                }
            }
        }
        results
    }

    fn spawn_reader(&self) -> mpsc::Sender<Batch> {
        let (batches, incoming) = mpsc::channel::<Batch>();
        let read_one = Arc::clone(&self.read_one);
        // A reader that can't start drops `incoming`, and the send fails.
        let _ = thread::Builder::new()
            .name("process-census-reader".into())
            .spawn(move || {
                // It ends once no request can send it another batch.
                for batch in incoming {
                    for (pid, unread) in batch.processes {
                        if batch
                            .progress
                            .send(Progress::Reading(pid, unread.start_time))
                            .is_err()
                        {
                            break;
                        }
                        let command = read_one(pid, &unread)
                            .unwrap_or_else(|| unread.shown_without_command_line());
                        let read = Read {
                            pid,
                            start_time: unread.start_time,
                            command,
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
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests;
