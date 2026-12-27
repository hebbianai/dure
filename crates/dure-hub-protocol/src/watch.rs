//! Being told, while the phone shows something, that it changed.
//!
//! A watch is one stream the phone holds open while a screen is shown. The
//! desktop writes one frame per signal and nothing else: no frame carries
//! what changed, so a watch adds nothing to what crosses, and the phone
//! reads the screen's document again with its own request, exactly as a poll
//! would. The phone keeps its interval as the fallback.
//!
//! Each document that offers a watch has its own request and its own frame,
//! so the frame carries that document's version and refusal codes: a chat-owned
//! agent's conversation (`agent_chat`, `AgentChatWatchV1`) and a terminal
//! agent's transcript (`conversation`, `ConversationWatchV1`). The signal is
//! this one.
//!
//! Every side that serves a watch paces it the same way ([`serve`]): it says
//! `watching` once it holds what it watches, then one frame per change,
//! coalesced ([`WatchPace`]), and `quiet` while nothing changes. It ends when
//! what it watches ends, or when a write finds the phone gone. The desktop
//! hub serves its watches by it, and so does a server's `hmux mobile-gateway`
//! for the transcript a phone follows over SSH, whose frames carry what was
//! appended (`conversation::ConversationFollowEvent`).

use crate::frame::FrameError;
use crate::hello::CLIENT_READ_TIMEOUT;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::time::{Duration, Instant};

/// One watch frame's limit. It never carries conversation text.
pub const MAX_WATCH_EVENT_BYTES: usize = 4 * 1024;

/// What one frame of a watch says.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WatchSignal {
    /// The watch is open, and every change from here on is told. Read once
    /// now: a change between the last read and this point is told by nothing
    /// else.
    Watching,
    /// It changed: read it again.
    Changed,
    /// Nothing changed for a while. Written so a phone that left is noticed
    /// and the desktop lets go of what it watches, and so the phone can tell a
    /// quiet watch from a lost one.
    Quiet,
    /// The watch could not open. The frame's `code` says why; the stream ends.
    Refused,
    /// A signal a later desktop writes. Reading again is always safe.
    #[serde(other)]
    Unknown,
}

/// What a watched source said within one wait.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Change {
    Changed,
    Silent,
    Ended,
}

/// What one watch waits on. Dropping it lets go of what it watches.
pub trait Changes: Send {
    /// The next change within `wait`.
    fn next(&self, wait: Duration) -> Change;

    /// What ends it from another thread: a wait for the next change then
    /// answers [`Change::Ended`] instead of lasting on. It may be called more
    /// than once, and after this is dropped, and keeps nothing of it alive.
    fn ender(&self) -> Ender;
}

/// See [`Changes::ender`].
pub type Ender = Box<dyn Fn() + Send + Sync>;

/// How a watch paces what it writes.
#[derive(Clone, Copy, Debug)]
pub struct WatchPace {
    /// A change is told at once; changes within this window after it are
    /// told once, at its end. A burst of changes costs the phone a bounded
    /// number of reads, and the last change is never left untold.
    pub coalesce: Duration,
    /// How long a watch stays silent before it says so.
    pub quiet: Duration,
}

impl WatchPace {
    /// The quiet interval every watch is served at: well below the phone's
    /// read timeout ([`CLIENT_READ_TIMEOUT`]), so a quiet watch is not taken
    /// for a lost one, and a phone that left is noticed on the next write.
    pub const QUIET: Duration = Duration::from_secs(8);
}

const _: () = assert!(
    WatchPace::QUIET.as_millis() * 2 <= CLIENT_READ_TIMEOUT.as_millis(),
    "a quiet watch must speak at least twice within the phone's read timeout"
);

/// Write one frame.
pub fn tell(out: &mut impl Write, framed: Result<Vec<u8>, FrameError>) -> std::io::Result<()> {
    let framed = framed
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string()))?;
    out.write_all(&framed)?;
    out.flush()
}

/// Serve one watch until `changes` ends or `say` fails: the phone went away,
/// or the side serving it has nothing more to say. `say` writes one signal in
/// the watched document's frame.
pub fn serve(
    changes: &dyn Changes,
    pace: WatchPace,
    mut say: impl FnMut(WatchSignal) -> std::io::Result<()>,
) {
    serve_where_told(changes, pace, |signal| say(signal).map(|()| true));
}

/// As [`serve`], for a side that may find a change not worth a frame: `say`
/// answers whether it wrote one. The quiet interval counts from the last
/// frame written, so a change left out never lengthens the phone's wait.
pub fn serve_where_told(
    changes: &dyn Changes,
    pace: WatchPace,
    mut say: impl FnMut(WatchSignal) -> std::io::Result<bool>,
) {
    if say(WatchSignal::Watching).is_err() {
        return;
    }
    let mut wrote_at = Instant::now();
    let mut told_at: Option<Instant> = None;
    let mut untold = false;
    loop {
        let wait = match told_at {
            Some(at) if untold => pace.coalesce.saturating_sub(at.elapsed()),
            _ => pace.quiet.saturating_sub(wrote_at.elapsed()),
        };
        let signal = match changes.next(wait) {
            Change::Changed if told_at.is_some_and(|at| at.elapsed() < pace.coalesce) => {
                untold = true;
                continue;
            }
            Change::Changed => WatchSignal::Changed,
            Change::Silent if untold => WatchSignal::Changed,
            Change::Silent => WatchSignal::Quiet,
            Change::Ended => {
                if untold {
                    let _ = say(WatchSignal::Changed);
                }
                return;
            }
        };
        match say(signal) {
            Ok(true) => wrote_at = Instant::now(),
            Ok(false) => {}
            Err(_) => return,
        }
        if signal == WatchSignal::Changed {
            told_at = Some(Instant::now());
            untold = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};

    /// Changes sent on a channel; the channel closing ends them.
    struct Sent(Mutex<Receiver<()>>);

    impl Changes for Sent {
        fn next(&self, wait: Duration) -> Change {
            match self.0.lock().unwrap().recv_timeout(wait) {
                Ok(()) => Change::Changed,
                Err(RecvTimeoutError::Timeout) => Change::Silent,
                Err(RecvTimeoutError::Disconnected) => Change::Ended,
            }
        }

        fn ender(&self) -> Ender {
            Box::new(|| ())
        }
    }

    fn sent() -> (Sender<()>, Sent) {
        let (sender, receiver) = channel();
        (sender, Sent(Mutex::new(receiver)))
    }

    /// The phone end of a watch: the signals that reached it, until it leaves
    /// after `stays` frames.
    struct Phone {
        signals: Vec<WatchSignal>,
        stays: usize,
    }

    impl Phone {
        fn staying() -> Self {
            Self {
                signals: Vec::new(),
                stays: usize::MAX,
            }
        }
    }

    impl Write for Phone {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            if self.stays == 0 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            self.stays -= 1;
            self.signals
                .push(serde_json::from_slice(buffer).expect("a signal"));
            Ok(buffer.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    const PACE: WatchPace = WatchPace {
        coalesce: Duration::from_millis(200),
        quiet: Duration::from_secs(30),
    };

    fn watch(changes: &Sent, phone: &mut Phone, pace: WatchPace) {
        serve(changes, pace, |signal| {
            tell(phone, Ok(serde_json::to_vec(&signal).expect("a signal")))
        });
    }

    /// A burst is told at once and once more at the end of the window, never
    /// once per change, and the last change is not left untold.
    #[test]
    fn a_burst_of_changes_is_told_twice() {
        let (sender, changes) = sent();
        for _ in 0..50 {
            sender.send(()).unwrap();
        }
        drop(sender);
        let mut phone = Phone::staying();
        watch(&changes, &mut phone, PACE);
        assert_eq!(
            phone.signals,
            [
                WatchSignal::Watching,
                WatchSignal::Changed,
                WatchSignal::Changed
            ]
        );
    }

    #[test]
    fn a_lone_change_is_told_once() {
        let (sender, changes) = sent();
        sender.send(()).unwrap();
        drop(sender);
        let mut phone = Phone::staying();
        watch(&changes, &mut phone, PACE);
        assert_eq!(phone.signals, [WatchSignal::Watching, WatchSignal::Changed]);
    }

    /// A quiet watch says so, and a phone that left is noticed on the next
    /// write, which ends the watch.
    #[test]
    fn a_quiet_watch_says_so_and_ends_when_the_phone_leaves() {
        let (_sender, changes) = sent();
        let mut phone = Phone {
            signals: Vec::new(),
            stays: 3,
        };
        let pace = WatchPace {
            coalesce: Duration::from_millis(200),
            quiet: Duration::from_millis(5),
        };
        watch(&changes, &mut phone, pace);
        assert_eq!(
            phone.signals,
            [
                WatchSignal::Watching,
                WatchSignal::Quiet,
                WatchSignal::Quiet
            ]
        );
    }

    /// A change left out doesn't start the quiet interval again.
    #[test]
    fn a_change_left_out_does_not_lengthen_the_silence() {
        /// One change after `TOOK`, then the end; keeps the waits asked for.
        struct OneChange(Mutex<Vec<Duration>>);
        const TOOK: Duration = Duration::from_millis(20);

        impl Changes for OneChange {
            fn next(&self, wait: Duration) -> Change {
                let mut waits = self.0.lock().unwrap();
                waits.push(wait);
                if waits.len() > 1 {
                    return Change::Ended;
                }
                std::thread::sleep(TOOK);
                Change::Changed
            }

            fn ender(&self) -> Ender {
                Box::new(|| ())
            }
        }

        let changes = OneChange(Mutex::default());
        serve_where_told(&changes, PACE, |signal| Ok(signal != WatchSignal::Changed));
        let waits = changes.0.into_inner().unwrap();
        assert!(waits[1] <= PACE.quiet - TOOK, "{waits:?}");
    }

    #[test]
    fn a_signal_a_later_desktop_adds_reads_as_unknown() {
        let signal: WatchSignal = serde_json::from_value(serde_json::json!("rewound")).unwrap();
        assert_eq!(signal, WatchSignal::Unknown);
        assert_eq!(
            serde_json::to_value(WatchSignal::Watching).unwrap(),
            serde_json::json!("watching")
        );
    }
}
