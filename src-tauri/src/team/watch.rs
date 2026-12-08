//! One organization's events as they happen (contract D0, 9.3).
//!
//! A watch is a session of its own that stays open. It goes on from the
//! host's cursor, which this device keeps in memory only: the host takes a
//! cursor for ten minutes at most, and an app that starts again watches
//! without one and reads again what it shows. A watch that the network, the
//! relay or a busy host ended comes back after the wait of 9.6. Only the
//! host's refusal ends it for good: the watcher was removed, or the
//! organization frozen.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use dure_hub_client::team::WatchFrame;
use dure_hub_client::{Backoff, HubClientError};
use dure_hub_protocol::team::MAX_TEAM_SMALL_BYTES;
use dure_team::frame::{Cursor, FromHost, ToHost};
use dure_team::identity::Use;
use serde_json::Value;

use super::client::{written, ClientError, DeviceClient, Failed, Watching};
use super::record::{Kept, RecordError};

/// What a watch tells the app, in order.
#[derive(Debug, PartialEq)]
pub enum WatchNews {
    /// The host's count, read as a watch opened, said this about the key.
    KeyUse(Use),
    /// What the watcher may see since its cursor: the host's `watched`
    /// document, without the cursor, which stays here. With `gap`, the app
    /// reads again what it shows.
    Watched(Value),
    /// The host closed the stream without a word (D0 3.4). It says nothing
    /// about this device's standing, and the watch comes back at the
    /// slowest pace. An app that hears it again and again says the host may
    /// no longer serve this device (11); a stream that opens counts anew.
    Silent,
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
    /// Ends the stream that is open now.
    closer: Option<Box<dyn FnOnce() + Send>>,
}

impl WatchStop {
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

    /// Whether `other` stops the same watch.
    pub(super) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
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

    fn released(&self) {
        self.lock().closer = None;
    }

    /// Waits `wait`, or less when the watch is stopped. Says whether to go
    /// on.
    fn wait(&self, wait: Duration) -> bool {
        let (stopping, stopped) = &*self.0;
        let stopping = stopping.lock().unwrap_or_else(PoisonError::into_inner);
        let (stopping, _) = stopped
            .wait_timeout_while(stopping, wait, |stopping| !stopping.stopped)
            .unwrap_or_else(PoisonError::into_inner);
        !stopping.stopped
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
        self.watch_waiting(kept, stop, news, &mut |wait| stop.wait(wait))
    }

    /// As [`Self::watch`], with `wait` to wait between two tries. It says
    /// whether to go on.
    pub(super) fn watch_waiting(
        &self,
        kept: &Kept,
        stop: &WatchStop,
        news: &mut dyn FnMut(WatchNews),
        wait: &mut dyn FnMut(Duration) -> bool,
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
            if stop.stopped() || !wait(backoff.next_wait(asked_for)) {
                return WatchEnd::Stopped;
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
fn read(
    stream: &mut dyn Watching,
    stop: &WatchStop,
    cursor: &mut Option<Cursor>,
    backoff: &mut Backoff,
    news: &mut dyn FnMut(WatchNews),
) -> Ended {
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
        *cursor = Some(newer);
        if let Some(document) = document {
            news(WatchNews::Watched(document));
        }
    }
}

/// A `watched` frame's document and the cursor it carries.
/// A `watched` frame's document, and the cursor taken out of it.
fn watched(frame: &[u8]) -> Option<(Cursor, Option<Value>)> {
    let FromHost::Watched { mut document } =
        serde_json::from_slice::<FromHost<Value, Value>>(frame).ok()?
    else {
        return None;
    };
    let cursor = document.as_object_mut()?.remove("cursor")?;
    let cursor = cursor.as_str().and_then(|text| Cursor::new(text).ok())?;
    Some((cursor, Some(document)))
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
