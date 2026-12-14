//! One organization's events as they happen (contract D0, 9.3).
//!
//! A watch is a session of its own that stays open. It goes on from the
//! host's cursor, which this device keeps in memory only: the host takes a
//! cursor for ten minutes at most, and an app that starts again watches
//! without one and reads again what it shows. A watch that the network, the
//! relay or a busy host ended comes back after the wait of 9.6, or at once
//! when this computer's own hub is its host and hosts again. Only the
//! host's refusal ends it for good: the watcher was removed, or the
//! organization frozen.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use dure_hub_client::team::WatchFrame;
use dure_hub_client::{Backoff, HubClientError};
use dure_hub_protocol::team::MAX_TEAM_SMALL_BYTES;
use dure_team::frame::{Cursor, FromHost, ToHost};
use dure_team::host::{Event, MAX_PAGE_ITEMS};
use dure_team::identity::Use;
use serde::Deserialize;
use serde_json::Value;

use super::client::{written, ClientError, DeviceClient, Failed, Watching};
use super::record::{Kept, RecordError};

/// What a watch tells the app, in order.
#[derive(Debug, PartialEq)]
pub enum WatchNews {
    /// The host's count, read as a watch opened, said this about the key.
    KeyUse(Use),
    /// What the watcher may see since its cursor, without the cursor, which
    /// stays here. With `gap`, the app reads again what it shows.
    Watched(WatchedPage),
    /// The host closed the stream without a word (D0 3.4). It says nothing
    /// about this device's standing, and the watch comes back at the
    /// slowest pace. An app that hears it again and again says the host may
    /// no longer serve this device (11); a stream that opens counts anew.
    Silent,
}

/// One page of what the watcher may see, as the core reads it.
#[derive(Debug, PartialEq)]
pub struct WatchedPage {
    /// The watcher was away: it reads again whatever it shows. Always so at
    /// the start of a watch without a cursor, whatever the host says, and
    /// when not every event could be read.
    pub gap: bool,
    pub events: Vec<Event>,
    pub more: bool,
    /// Events this build could not read, or more than a page holds.
    pub unread: usize,
}

/// Why a watch ended.
#[derive(Debug, PartialEq)]
pub enum WatchEnd {
    Stopped,
    /// The host refused the watcher, and said why in this document.
    Refused(Value),
    /// This device cannot watch: its record or its keys.
    Failed(ClientError),
}

/// Ends a watch from another thread, also one that waits for a frame or
/// before trying again.
#[derive(Clone, Default)]
pub struct WatchStop(Arc<(Mutex<Stopping>, Condvar)>);

#[derive(Default)]
struct Stopping {
    stopped: bool,
    /// The host may be back ([`WatchStop::nudge`]): the next wait that is the
    /// watch's own ends at once.
    nudged: bool,
    /// Ends the stream that is open now.
    closer: Option<Box<dyn FnOnce() + Send>>,
}

/// How a wait between two tries ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Waited {
    Over,
    /// The host may be back: it is tried at once.
    Nudged,
    Stopped,
}

impl WatchStop {
    /// Tells a watch that its host may be back: this computer's own hub hosts
    /// again, or the host took something the person did. One that waits to try a lost connection again
    /// tries at once, and one that is trying, or whose stream is dead and not
    /// yet known to be, does so once when that ends.
    /// A wait the host asked for, and the one after its silence, stay as long
    /// as they are (D0 9.6, 3.4).
    pub(super) fn nudge(&self) {
        self.lock().nudged = true;
        self.0 .1.notify_all();
    }

    pub fn stop(&self) {
        let (stopping, stopped) = &*self.0;
        let closer = {
            let mut stopping = stopping.lock().unwrap_or_else(PoisonError::into_inner);
            stopping.stopped = true;
            stopping.closer.take()
        };
        stopped.notify_all();
        if let Some(close) = closer {
            close();
        }
    }

    pub(super) fn stopped(&self) -> bool {
        self.lock().stopped
    }

    /// Keeps `closer` for the stream that just opened. Says false, and
    /// closes it, when the watch was stopped meanwhile.
    fn holding(&self, closer: Option<Box<dyn FnOnce() + Send>>) -> bool {
        let mut stopping = self.lock();
        if stopping.stopped {
            drop(stopping);
            if let Some(close) = closer {
                close();
            }
            return false;
        }
        stopping.closer = closer;
        true
    }

    /// A frame came: the host is there, and what said that it may be is
    /// answered. A nudge is for a loss now, not for one hours later, which
    /// has its own wait, spread at random.
    fn answered(&self) {
        self.lock().nudged = false;
    }

    fn released(&self) {
        self.lock().closer = None;
    }

    /// Waits `wait`, or less when the watch is stopped or, for a wait of its
    /// `own`, nudged.
    pub(super) fn wait(&self, wait: Duration, own: bool) -> Waited {
        let (stopping, changed) = &*self.0;
        let stopping = stopping.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut stopping, _) = changed
            .wait_timeout_while(stopping, wait, |stopping| {
                !stopping.stopped && !(own && stopping.nudged)
            })
            .unwrap_or_else(PoisonError::into_inner);
        if stopping.stopped {
            Waited::Stopped
        } else if own && std::mem::take(&mut stopping.nudged) {
            Waited::Nudged
        } else {
            Waited::Over
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Stopping> {
        self.0 .0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How one stream ended.
enum Ended {
    /// Try again after the wait, at least as long as the host asked for.
    Again(Option<Duration>),
    /// The host's silence: told, and tried again at the slowest pace.
    Silent,
    For(WatchEnd),
}

/// The wait after a host's silence: the longest of the backoff (9.6).
const AFTER_SILENCE: Duration = Duration::from_secs(60);

impl DeviceClient {
    /// Watches `kept`'s organization until `stop` or the host ends it. Each
    /// piece of news goes to `news` as it comes.
    ///
    /// One watch per organization: the host ends the older of two (9.3),
    /// and two would take turns. A `stop` while a stream is being opened
    /// takes effect once the opening ends, within the call deadline.
    pub fn watch(
        &self,
        kept: &Kept,
        stop: &WatchStop,
        news: &mut dyn FnMut(WatchNews),
    ) -> WatchEnd {
        self.watch_waiting(kept, stop, news, &mut |wait, own| stop.wait(wait, own))
    }

    /// As [`Self::watch`], with `wait` to wait between two tries. It is told
    /// whether the wait is the watch's own, which a nudge may end, or one the
    /// host asked for.
    pub(super) fn watch_waiting(
        &self,
        kept: &Kept,
        stop: &WatchStop,
        news: &mut dyn FnMut(WatchNews),
        wait: &mut dyn FnMut(Duration, bool) -> Waited,
    ) -> WatchEnd {
        let mut cursor = None;
        let mut backoff = Backoff::default();
        loop {
            if stop.stopped() {
                return WatchEnd::Stopped;
            }
            let asked_for = match self.watch_once(kept, stop, &mut cursor, &mut backoff, news) {
                Ended::Again(asked_for) => asked_for,
                Ended::Silent => {
                    news(WatchNews::Silent);
                    Some(AFTER_SILENCE)
                }
                Ended::For(end) => return end,
            };
            if stop.stopped() {
                return WatchEnd::Stopped;
            }
            match wait(backoff.next_wait(asked_for), asked_for.is_none()) {
                Waited::Over => {}
                // Not there yet after all, it is tried soon again.
                Waited::Nudged => backoff = Backoff::default(),
                Waited::Stopped => return WatchEnd::Stopped,
            }
        }
    }

    /// One stream, from `cursor`, until it ends.
    fn watch_once(
        &self,
        kept: &Kept,
        stop: &WatchStop,
        cursor: &mut Option<Cursor>,
        backoff: &mut Backoff,
        news: &mut dyn FnMut(WatchNews),
    ) -> Ended {
        let frame = match written(
            &ToHost::<Value>::Watch {
                requires: vec!["watch.v1".to_owned()],
                cursor: cursor.clone(),
            },
            MAX_TEAM_SMALL_BYTES,
        ) {
            Ok(frame) => frame,
            Err(error) => return Ended::For(WatchEnd::Failed(error)),
        };
        let mut stream =
            match self.session(kept, |calls, host, sign| calls.watch(host, sign, &frame)) {
                Ok((stream, key_use)) => {
                    news(WatchNews::KeyUse(key_use));
                    stream
                }
                Err(Failed { error, key_use }) => {
                    if let Some(key_use) = key_use {
                        news(WatchNews::KeyUse(key_use));
                    }
                    return ended_by(error);
                }
            };
        if !stop.holding(stream.closer()) {
            return Ended::For(WatchEnd::Stopped);
        }
        let ended = read(stream.as_mut(), stop, cursor, backoff, news);
        stop.released();
        ended
    }
}

/// Reads one stream until it ends, keeping the newest cursor.
///
/// A stream opened without a cursor is a gap on this app's own account (9.3):
/// its first news says so, also when that is a quiet frame.
fn read(
    stream: &mut dyn Watching,
    stop: &WatchStop,
    cursor: &mut Option<Cursor>,
    backoff: &mut Backoff,
    news: &mut dyn FnMut(WatchNews),
) -> Ended {
    let mut gap_owed = cursor.is_none();
    loop {
        // Also where the stream has no closer: a quiet frame comes every
        // few seconds.
        if stop.stopped() {
            return Ended::For(WatchEnd::Stopped);
        }
        let next = match stream.next_frame() {
            Ok(WatchFrame::Watched(frame)) => watched(&frame),
            Ok(WatchFrame::Quiet(frame)) => quiet(&frame).map(|cursor| (cursor, None)),
            Err(error) => return ended_by(super::client::ended_by(error)),
        };
        // A frame this client cannot read ends the stream, and the next one
        // goes on from the last cursor that was read.
        let Some((newer, document)) = next else {
            return Ended::Again(None);
        };
        // The stream works: the next wait starts over.
        backoff.succeeded();
        stop.answered();
        *cursor = Some(newer);
        let page = match document {
            Some(mut page) => {
                page.gap |= gap_owed;
                Some(page)
            }
            None => gap_owed.then(|| WatchedPage {
                gap: true,
                events: Vec::new(),
                more: false,
                unread: 0,
            }),
        };
        if let Some(page) = page {
            gap_owed = false;
            news(WatchNews::Watched(page));
        }
    }
}

/// A `watched` document with its events not read yet.
#[derive(Deserialize)]
struct Unread {
    gap: bool,
    events: Vec<Value>,
    cursor: Cursor,
    more: bool,
}

/// A `watched` frame's page, and the cursor taken out of it.
///
/// Its events are read one by one, at most as many as a page holds. One
/// this build cannot read, or one past that, is left out and makes the page
/// a gap: the watch goes on from the cursor, and the window reads again.
fn watched(frame: &[u8]) -> Option<(Cursor, Option<WatchedPage>)> {
    let FromHost::Watched { document } =
        serde_json::from_slice::<FromHost<Unread, Value>>(frame).ok()?
    else {
        return None;
    };
    let Unread {
        gap,
        events: written,
        cursor,
        more,
    } = document;
    let total = written.len();
    let events: Vec<Event> = written
        .into_iter()
        .take(MAX_PAGE_ITEMS)
        .filter_map(|event| serde_json::from_value(event).ok())
        .collect();
    let unread = total - events.len();
    let page = WatchedPage {
        gap: gap || unread > 0,
        events,
        more,
        unread,
    };
    Some((cursor, Some(page)))
}

fn quiet(frame: &[u8]) -> Option<Cursor> {
    match serde_json::from_slice::<FromHost<Value, Value>>(frame).ok()? {
        FromHost::Quiet { cursor } => Some(cursor),
        _ => None,
    }
}

/// What a watch does after `error`.
fn ended_by(error: ClientError) -> Ended {
    match error {
        // A busy host says when to come back (9.6). Any other refusal is
        // the host ending the watch: the watcher was removed, or the
        // organization frozen.
        ClientError::Refused(document) if busy(&document) => Ended::Again(retry_after(&document)),
        ClientError::Refused(document) => Ended::For(WatchEnd::Refused(document)),
        // Nothing about this device's standing: the network, the relay, a
        // host that is away or wrote what it should not, or a write of this
        // device's own that may go through next time.
        ClientError::Hub(HubClientError::Silent) => Ended::Silent,
        ClientError::Hub(_)
        | ClientError::Frame
        | ClientError::Record(RecordError::Io(_) | RecordError::Keystore(_)) => Ended::Again(None),
        error => Ended::For(WatchEnd::Failed(error)),
    }
}

/// Whether a refusal is a busy host's: `{ "refused": "busy", "why": {
/// "retryAfterMs" } }` (D0 11, the core's written form).
fn busy(document: &Value) -> bool {
    document.get("refused").and_then(Value::as_str) == Some("busy")
}

/// The wait a busy host asked for, when it is a number of milliseconds.
fn retry_after(document: &Value) -> Option<Duration> {
    document
        .get("why")?
        .get("retryAfterMs")?
        .as_u64()
        .map(Duration::from_millis)
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
