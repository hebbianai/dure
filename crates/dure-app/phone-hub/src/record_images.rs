//! The images of the person's message a phone's chat showed last, kept for a
//! moment so that message's thumbnails cost this desktop one Host handshake
//! and one read of its transcript record however many it holds (#951).
//!
//! The phone asks for one image at a time (`ConversationImageV1`): one image
//! an answer keeps each inside the phone's frame bound. Without this, twenty
//! pictures in one message would be twenty handshakes and twenty reads and
//! parses of a record that can be 64 MiB.
//!
//! The words of the message a picture it attached as a file is read against
//! (`ConversationAttachmentV1`) are kept the same way ([`RecordWords`]), so
//! all of a message's pictures cost one read of its record too.
//!
//! What is kept is the last record read, for [`KEPT_FOR`], then dropped by
//! the cache's one dropper thread, which runs while something is kept. A
//! request for a record another request is reading waits for that read
//! instead of starting its own, so the phone's two reads at once share one.
//! A failed read is not kept: the next request tries again.

use dure_provider_profile::transcript::TranscriptImage;
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

/// How long a record's images are kept after they were read.
pub const KEPT_FOR: Duration = Duration::from_secs(30);

/// The longest a request waits for another request's read of the same
/// record before reading it itself; inside the phone's wait for an answer.
const WAIT_FOR_READ: Duration = Duration::from_secs(15);

/// One record of one session's conversation, as an image request names it.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct RecordKey {
    pub workspace_id: String,
    pub session_id: String,
    pub conversation_id: String,
    pub record: u64,
}

/// The last record whose images were read: each in its place, `None`
/// where one cannot be shown.
pub type RecordImages = RecordCache<Vec<Option<TranscriptImage>>>;

/// The words of the last person's message whose attached pictures were read.
pub type RecordWords = RecordCache<String>;

struct State<T> {
    kept: Option<(RecordKey, Instant, Arc<T>)>,
    reading: Vec<RecordKey>,
    /// Whether the dropper thread runs.
    dropping: bool,
}

impl<T> Default for State<T> {
    fn default() -> Self {
        Self {
            kept: None,
            reading: Vec::new(),
            dropping: false,
        }
    }
}

impl<T> State<T> {
    fn drop_stale(&mut self, now: Instant, kept_for: Duration) {
        if self
            .kept
            .as_ref()
            .is_some_and(|(_, at, _)| now.saturating_duration_since(*at) >= kept_for)
        {
            self.kept = None;
        }
    }

    fn kept_for(&self, key: &RecordKey) -> Option<Arc<T>> {
        self.kept
            .as_ref()
            .filter(|(kept, _, _)| kept == key)
            .map(|(_, _, value)| Arc::clone(value))
    }
}

/// What one record read gave, kept for the next request about that record.
pub struct RecordCache<T> {
    state: Mutex<State<T>>,
    read_done: Condvar,
    kept_for: Duration,
    /// How many dropper threads were started.
    #[cfg(test)]
    droppers: AtomicUsize,
}

impl<T: Send + Sync + 'static> RecordCache<T> {
    #[must_use]
    pub fn new(kept_for: Duration) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::default()),
            read_done: Condvar::new(),
            kept_for,
            #[cfg(test)]
            droppers: AtomicUsize::new(0),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// What `key`'s record gave: the kept value while it is this record's
    /// and fresh, otherwise what `read` returns, kept for the next request.
    pub fn get<E>(
        self: &Arc<Self>,
        key: &RecordKey,
        read: impl FnOnce() -> Result<T, E>,
    ) -> Result<Arc<T>, E> {
        let deadline = Instant::now() + WAIT_FOR_READ;
        let mut state = self.lock();
        loop {
            state.drop_stale(Instant::now(), self.kept_for);
            if let Some(value) = state.kept_for(key) {
                return Ok(value);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if !state.reading.contains(key) || left.is_zero() {
                break;
            }
            state = self
                .read_done
                .wait_timeout(state, left)
                .unwrap_or_else(|error| error.into_inner())
                .0;
        }
        state.reading.push(key.clone());
        drop(state);

        let read = read().map(Arc::new);
        let mut state = self.lock();
        if let Some(place) = state.reading.iter().position(|reading| reading == key) {
            state.reading.remove(place);
        }
        if let Ok(value) = &read {
            state.kept = Some((key.clone(), Instant::now(), Arc::clone(value)));
            if !state.dropping {
                state.dropping = self.start_dropper(Arc::downgrade(self));
            }
        }
        drop(state);
        self.read_done.notify_all();
        read
    }

    /// Drop what was kept once it is stale, whether or not another request
    /// comes: a record's images can be tens of megabytes. One thread does
    /// it while anything is kept, sleeping until what is kept now goes
    /// stale, and ends once nothing is; whether it started is returned.
    fn start_dropper(&self, this: Weak<Self>) -> bool {
        let kept_for = self.kept_for;
        let started = std::thread::Builder::new()
            .name("hub-record-cache".into())
            .spawn(move || {
                loop {
                    let Some(cache) = this.upgrade() else {
                        return;
                    };
                    let wait = {
                        let mut state = cache.lock();
                        let now = Instant::now();
                        state.drop_stale(now, kept_for);
                        match &state.kept {
                            Some((_, at, _)) => {
                                kept_for.saturating_sub(now.saturating_duration_since(*at))
                            }
                            None => {
                                state.dropping = false;
                                return;
                            }
                        }
                    };
                    drop(cache);
                    std::thread::sleep(wait);
                }
            })
            .is_ok();
        #[cfg(test)]
        if started {
            self.droppers.fetch_add(1, Ordering::SeqCst);
        }
        started
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn key(record: u64) -> RecordKey {
        RecordKey {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            conversation_id: "conversation-1".into(),
            record,
        }
    }

    fn png() -> Vec<Option<TranscriptImage>> {
        vec![
            Some(TranscriptImage {
                mime: "image/png".into(),
                data_b64: "iVBORw0KGgo=".into(),
            }),
            None,
        ]
    }

    #[test]
    fn a_messages_images_are_read_once_for_all_of_its_thumbnails() {
        let images = RecordImages::new(KEPT_FOR);
        let reads = AtomicUsize::new(0);
        for _ in 0..20 {
            let found = images.get(&key(7), || -> Result<_, ()> {
                reads.fetch_add(1, Ordering::SeqCst);
                Ok(png())
            });
            assert_eq!(found.unwrap().len(), 2);
        }
        assert_eq!(reads.load(Ordering::SeqCst), 1);

        // Another record, or the same one of another session, is read anew.
        let other = images.get(&key(8), || -> Result<_, ()> { Ok(Vec::new()) });
        assert!(other.unwrap().is_empty());
        let mut elsewhere = key(8);
        elsewhere.session_id = "session-2".into();
        let read_again = AtomicUsize::new(0);
        let _ = images.get(&elsewhere, || -> Result<_, ()> {
            read_again.fetch_add(1, Ordering::SeqCst);
            Ok(Vec::new())
        });
        assert_eq!(read_again.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_failed_read_is_not_kept() {
        let images = RecordImages::new(KEPT_FOR);
        assert_eq!(
            images.get(&key(7), || Err::<Vec<_>, _>("busy")).err(),
            Some("busy")
        );
        let found = images.get(&key(7), || -> Result<_, &str> { Ok(png()) });
        assert_eq!(found.unwrap().len(), 2);
    }

    #[test]
    fn what_was_kept_goes_stale() {
        let images = RecordImages::new(Duration::ZERO);
        let reads = AtomicUsize::new(0);
        for _ in 0..2 {
            let _ = images.get(&key(7), || -> Result<_, ()> {
                reads.fetch_add(1, Ordering::SeqCst);
                Ok(png())
            });
        }
        assert_eq!(reads.load(Ordering::SeqCst), 2);
    }

    /// Many records read in turn start one dropper, which ends once nothing
    /// is kept; the next record read starts it again.
    #[test]
    fn one_dropper_runs_while_anything_is_kept() {
        let images = RecordImages::new(Duration::from_millis(200));
        for record in 0..10 {
            let _ = images.get(&key(record), || -> Result<_, ()> { Ok(png()) });
        }
        assert_eq!(images.droppers.load(Ordering::SeqCst), 1);
        let deadline = Instant::now() + Duration::from_secs(10);
        while images.lock().dropping {
            assert!(Instant::now() < deadline, "the dropper ends");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(images.lock().kept.is_none());
        let _ = images.get(&key(99), || -> Result<_, ()> { Ok(png()) });
        assert_eq!(images.droppers.load(Ordering::SeqCst), 2);
    }

    /// Two thumbnails of one message asked at once share the one read.
    #[test]
    fn a_request_waits_for_the_read_already_under_way() {
        let images = RecordImages::new(KEPT_FOR);
        let (started, reading) = mpsc::channel();
        let (finish, finished) = mpsc::channel::<()>();
        let first = {
            let images = Arc::clone(&images);
            std::thread::spawn(move || {
                images.get(&key(7), move || -> Result<_, ()> {
                    started.send(()).unwrap();
                    finished.recv().unwrap();
                    Ok(png())
                })
            })
        };
        reading.recv().unwrap();
        let second = {
            let images = Arc::clone(&images);
            std::thread::spawn(move || {
                images.get(&key(7), || -> Result<_, ()> {
                    panic!("the read under way answers this request too")
                })
            })
        };
        // Let the second request find the read under way, then finish it.
        std::thread::sleep(Duration::from_millis(50));
        finish.send(()).unwrap();
        let first = first.join().unwrap().unwrap();
        let second = second.join().unwrap().unwrap();
        assert!(Arc::ptr_eq(&first, &second));
    }
}
