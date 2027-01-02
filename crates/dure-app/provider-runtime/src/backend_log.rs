//! The backend's own log, `<backend>/logs/backend.log`: what a backend could
//! otherwise tell nobody, since its error output goes nowhere on a normal
//! start (#2570).
//!
//! One JSON line per event: the time, the Dure release, the backend's
//! generation, the event's name and its fields. What an event may hold is
//! decided by [`event`], which takes no text from run time.
//!
//! - [`record`] never waits. A thread of its own writes; when it falls behind
//!   or the disk refuses a line, the events it lost are counted, and the count
//!   is written once there is room.
//! - The same event again within [`REPEAT_WINDOW`] is counted, not written,
//!   so a loop can't push everything else out.
//! - The file is bounded, with one previous file, and the owner's only
//!   ([`BoundedLog`]).
//!
//! The log stays on this computer. Feedback and diagnostics don't read it.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Map, Value};

use crate::bounded_log::BoundedLog;
use crate::{ControlPlaneError, control_plane_build_identity};

pub mod event;

use event::{Count, Event, FileStep, Generation, LogField, OwnFile, SystemRefusal};

pub const LOG_FILE: &str = "backend.log";
/// How long the same event again is only counted.
pub(crate) const REPEAT_WINDOW: Duration = Duration::from_secs(10 * 60);
/// The different events one window has lines for. More are only counted.
pub(crate) const MAX_WINDOWS: usize = 64;
/// The events that may wait for the writer.
const QUEUE: usize = 256;
/// The longest a backend that is ending waits for its last lines.
const FLUSH_WAIT: Duration = Duration::from_millis(500);

static WRITER: OnceLock<SyncSender<Message>> = OnceLock::new();
/// What [`record_once_open`] keeps.
static BEFORE_THE_LOG: Mutex<Vec<(Event, SystemTime)>> = Mutex::new(Vec::new());
/// The events [`record`] could not hand over.
static NOT_TAKEN: AtomicU64 = AtomicU64::new(0);

enum Message {
    Event(Event, SystemTime),
    /// The generation this backend runs as, known once it is prepared.
    Generation(Option<Generation>),
    /// Answer whether lines land.
    Check(SyncSender<bool>),
    /// Write what is only counted so far, then answer.
    Flush(SyncSender<()>),
}

/// Starts this process's log in `<backend_root>/logs` and has every panic
/// leave a line in it. A process has one log; a second call fails. While the
/// file can't be written, what is lost is counted, and `is_on` says so.
pub fn install(backend_root: &Path) -> Result<(), ControlPlaneError> {
    let lines = Lines::new(BoundedLog::unopened(backend_root, LOG_FILE));
    let (sender, receiver) = sync_channel(QUEUE);
    {
        let mut waiting = BEFORE_THE_LOG
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        WRITER
            .set(sender.clone())
            .map_err(|_| ControlPlaneError::Invalid("backend log is already installed"))?;
        // Only for the process's one log: a second writer, even one that ends
        // at once, would take the count of lost events with it.
        std::thread::Builder::new()
            .name("backend-log".into())
            .spawn(move || write_all(&receiver, lines))?;
        for (event, at) in waiting.drain(..) {
            hand_over(&sender, Message::Event(event, at));
        }
    }

    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(event::CodePlace::from);
        note_panic_place(place.clone());
        record(event::backend_panicked(
            place,
            event::FixedMessage::of(info),
        ));
        previous_hook(info);
    }));
    Ok(())
}

thread_local! {
    static LAST_PANIC_PLACE: std::cell::RefCell<Option<event::CodePlace>> =
        const { std::cell::RefCell::new(None) };
}

/// Remembers where the panic on this thread happened so a supervisor catching
/// the unwind on the same thread can report the safe source location without
/// keeping dynamic panic text. Uses `try_with`/`try_borrow_mut` so a panic
/// during TLS teardown never double-panics.
fn note_panic_place(place: Option<event::CodePlace>) {
    let _ = LAST_PANIC_PLACE.try_with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut() {
            *slot = place;
        }
    });
}

/// Takes the source location remembered for the latest panic on this thread.
pub fn take_last_panic_place() -> Option<event::CodePlace> {
    LAST_PANIC_PLACE
        .try_with(|slot| slot.try_borrow_mut().ok().and_then(|mut slot| slot.take()))
        .ok()
        .flatten()
}

/// Whether lines land in this process's log, as its writer finds it now. Waits
/// for the writer, so not for an async thread.
pub fn is_on() -> bool {
    let Some(writer) = WRITER.get() else {
        return false;
    };
    let (answer, lands) = sync_channel(1);
    match writer.try_send(Message::Check(answer)) {
        // A writer that is busy or slow is not off; one that is gone is.
        Ok(()) => !matches!(
            lands.recv_timeout(FLUSH_WAIT),
            Ok(false) | Err(RecvTimeoutError::Disconnected)
        ),
        Err(TrySendError::Full(_)) => true,
        Err(TrySendError::Disconnected(_)) => false,
    }
}

fn hand_over(writer: &SyncSender<Message>, message: Message) {
    if writer.try_send(message).is_err() {
        NOT_TAKEN.fetch_add(1, Ordering::Relaxed);
    }
}

/// Records `event`. Returns at once, and does nothing in a process without a
/// log.
pub fn record(event: Event) {
    let Some(writer) = WRITER.get() else {
        #[cfg_attr(not(test), cfg(feature = "test-support"))]
        RECORDED.with_borrow_mut(|recorded| recorded.push(event));
        return;
    };
    hand_over(writer, Message::Event(event, SystemTime::now()));
}

/// Records that `step` failed for a file of Dure's own, with the system's
/// number for why.
pub fn record_file_failed(file: OwnFile, step: FileStep, error: &impl SystemRefusal) {
    record(event::own_file_failed(file, step, error.system_code()));
}

/// Keeps `event` until this process has a log: for what happens on the way to
/// one.
pub fn record_once_open(event: Event) {
    // Held while `install` takes what waits, so none comes after that.
    let mut waiting = BEFORE_THE_LOG
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if WRITER.get().is_some() {
        return record(event);
    }
    #[cfg_attr(not(test), cfg(feature = "test-support"))]
    RECORDED.with_borrow_mut(|recorded| recorded.push(event.clone()));
    if waiting.len() < QUEUE {
        waiting.push((event, SystemTime::now()));
    } else {
        NOT_TAKEN.fetch_add(1, Ordering::Relaxed);
    }
}

/// Names the generation this backend runs as in every later line.
pub fn runs_as(generation: &str) {
    if let Some(writer) = WRITER.get() {
        let _ = writer.try_send(Message::Generation(Generation::of(generation)));
    }
}

#[cfg_attr(not(test), cfg(feature = "test-support"))]
thread_local! {
    static RECORDED: std::cell::RefCell<Vec<Event>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What this test's thread recorded since it last asked.
#[cfg_attr(not(test), cfg(feature = "test-support"))]
pub fn take_recorded() -> Vec<Event> {
    RECORDED.take()
}

/// Waits until everything recorded so far is written, for at most
/// [`FLUSH_WAIT`], and says whether the writer answered; without a log there is
/// nothing to wait for. For a backend that is ending.
pub fn flush() -> bool {
    let Some(writer) = WRITER.get() else {
        return true;
    };
    let deadline = Instant::now() + FLUSH_WAIT;
    let (done, written) = sync_channel(1);
    let mut message = Message::Flush(done);
    // The queue can be full of what is to be written.
    while let Err(TrySendError::Full(returned)) = writer.try_send(message) {
        if Instant::now() >= deadline {
            return false;
        }
        message = returned;
        std::thread::sleep(Duration::from_millis(2));
    }
    written
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .is_ok()
}

/// Flushes when the backend ends, however it ends: by returning, by an error
/// or by a panic.
pub struct FlushAtEnd;

impl Drop for FlushAtEnd {
    fn drop(&mut self) {
        flush();
    }
}

fn write_all(receiver: &Receiver<Message>, mut lines: Lines) {
    loop {
        let message = receiver.recv_timeout(lines.next_due(Instant::now()));
        lines.not_written += NOT_TAKEN.swap(0, Ordering::Relaxed);
        match message {
            Ok(Message::Event(event, at)) => lines.take(event, at, Instant::now()),
            Ok(Message::Generation(generation)) => lines.generation = generation,
            Ok(Message::Check(answer)) => {
                let _ = answer.try_send(lines.land(SystemTime::now()));
            }
            Ok(Message::Flush(done)) => {
                lines.settle(None);
                lines.write_lost(SystemTime::now());
                let _ = done.try_send(());
            }
            Err(RecvTimeoutError::Timeout) => {
                lines.settle(Some(Instant::now()));
                lines.write_lost(SystemTime::now());
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// An event that was written, and how often it came again since.
struct Window {
    ends: Instant,
    event: Event,
    at: SystemTime,
    repeated: u64,
}

/// Turns events into lines of the log.
pub(crate) struct Lines {
    pub(crate) log: BoundedLog,
    pub(crate) generation: Option<Generation>,
    /// Oldest first.
    windows: VecDeque<Window>,
    not_written: u64,
}

impl Lines {
    pub(crate) fn new(log: BoundedLog) -> Self {
        Self {
            log,
            generation: None,
            windows: VecDeque::new(),
            not_written: 0,
        }
    }

    pub(crate) fn take(&mut self, event: Event, at: SystemTime, now: Instant) {
        self.settle(Some(now));
        if let Some(window) = self
            .windows
            .iter_mut()
            .find(|window| window.event.repeats(&event))
        {
            window.repeated += 1;
            window.event = event;
            window.at = at;
            return;
        }
        if self.windows.len() == MAX_WINDOWS {
            self.not_written += 1;
            return;
        }
        self.write(&event, at, 0);
        self.windows.push_back(Window {
            ends: now + REPEAT_WINDOW,
            event,
            at,
            repeated: 0,
        });
    }

    /// Writes the count of each event that came again in a window that ended
    /// by `now`, or in any window without one.
    pub(crate) fn settle(&mut self, now: Option<Instant>) {
        while self
            .windows
            .front()
            .is_some_and(|window| now.is_none_or(|now| window.ends <= now))
        {
            if let Some(window) = self.windows.pop_front()
                && window.repeated > 0
            {
                self.write(&window.event, window.at, window.repeated);
            }
        }
    }

    /// How long nothing is due.
    fn next_due(&self, now: Instant) -> Duration {
        self.windows
            .front()
            .map_or(REPEAT_WINDOW, |window| window.ends.duration_since(now))
    }

    /// Whether a line can be written now: its file opens, and the count of
    /// what was lost before, if anything was, is written.
    pub(crate) fn land(&mut self, at: SystemTime) -> bool {
        self.write_lost(at);
        self.not_written == 0 && self.log.file().is_ok()
    }

    pub(crate) fn write_lost(&mut self, at: SystemTime) {
        if self.not_written > 0 {
            let lost = event::events_not_written(Count(self.not_written));
            if self.append(&lost, at, 0) {
                self.not_written = 0;
            }
        }
    }

    fn write(&mut self, event: &Event, at: SystemTime, repeated: u64) {
        self.write_lost(at);
        if !self.append(event, at, repeated) {
            // A line with a count stands for that many events.
            self.not_written += repeated.max(1);
        }
    }

    fn append(&mut self, event: &Event, at: SystemTime, repeated: u64) -> bool {
        let at = DateTime::<Utc>::from(at).to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut line = Map::new();
        line.insert("at".into(), at.into());
        line.insert(
            "version".into(),
            control_plane_build_identity::release_version().into(),
        );
        line.insert("generation".into(), self.generation.value());
        line.insert("event".into(), event.name().into());
        for (name, value) in event.fields() {
            line.insert(name.into(), value.clone());
        }
        if repeated > 0 {
            line.insert("repeated".into(), repeated.into());
        }
        let line = format!("{}\n", Value::Object(line));
        self.log.append(line.as_bytes()).is_ok()
    }
}
