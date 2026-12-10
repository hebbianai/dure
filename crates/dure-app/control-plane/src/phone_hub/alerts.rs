//! The one owner of phone alerts in this backend (#1246 S3).
//!
//! Every alert leaves through [`AlertOwner::raise`], whoever raised it: the
//! desktop's screen through `phone_hub.alert`, and the hub's own watch. The
//! owner applies the person's rules to the watch's alerts, sends each episode
//! once to each phone, and tries again only the phones the service did not
//! take it for.
//!
//! What it dealt with is recorded in the hub's home ([`FILE`]), written only
//! while this backend holds the host lock, so a backend that starts again, or
//! replaces this one, does not send it again.

use crate::private_record;
use dure_hub_protocol::push::PushKind;
use dure_phone_hub::alerts::{
    AgentFacts, Alert, AlertRules, MAX_EVENT_ID_BYTES, Producer, Raised, held_by_rules,
};
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::push::{self, Delivery, PushService};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// The record, in the hub's home.
pub(crate) const FILE: &str = "alerts.json";
const VERSION: u32 = 1;
/// A record larger than this is not read.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// How many settled episodes the record keeps, the newest.
const MAX_SENT: usize = 512;
/// How many episodes may wait for a phone at once, the newest.
const MAX_PENDING: usize = 64;
/// A finished turn is news only while it is fresh: its push expires then.
const TURN_FINISHED_LIFETIME_MS: u64 = 5 * 60 * 1000;
/// The waits before a phone the service did not take an episode for is
/// tried again: the first, and the longest they grow to.
const FIRST_RETRY_MS: u64 = 5_000;
const LONGEST_RETRY_MS: u64 = 5 * 60 * 1000;

/// What is on disk.
#[derive(Default, Deserialize, Serialize)]
struct Record {
    alerts_version: u32,
    /// The episodes every phone has dealt with, the oldest first.
    #[serde(default)]
    sent: VecDeque<String>,
    /// The episodes some phone is still to be sent.
    #[serde(default)]
    pending: BTreeMap<String, Waiting>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct Waiting {
    /// The phones that have it, or will never take it, by device id.
    done: BTreeSet<String>,
    /// When it was first tried, in Unix milliseconds.
    first_tried_ms: u64,
    /// Not tried again before this, in Unix milliseconds.
    #[serde(skip)]
    not_before_ms: u64,
    #[serde(skip)]
    tries: u32,
}

impl Record {
    fn empty() -> Self {
        Self {
            alerts_version: VERSION,
            ..Self::default()
        }
    }

    /// At most what the record may hold, the newest.
    fn capped(mut self) -> Self {
        while self.sent.len() > MAX_SENT {
            self.sent.pop_front();
        }
        while self.pending.len() > MAX_PENDING {
            let oldest = self
                .pending
                .iter()
                .min_by_key(|(_, waiting)| waiting.first_tried_ms)
                .map(|(event, _)| event.clone());
            if let Some(oldest) = oldest {
                self.pending.remove(&oldest);
            }
        }
        self
    }

    fn settle(&mut self, event_id: &str) {
        self.pending.remove(event_id);
        if !self.sent.iter().any(|sent| sent == event_id) {
            self.sent.push_back(event_id.to_string());
        }
        while self.sent.len() > MAX_SENT {
            self.sent.pop_front();
        }
    }
}

struct State {
    record: Record,
    /// After the host lock went: nothing more is written.
    closed: bool,
    /// The episodes being sent now.
    in_flight: HashSet<String>,
    rules: AlertRules,
}

/// The owner, for as long as this backend holds the host lock.
pub(crate) struct AlertOwner {
    path: PathBuf,
    state: Mutex<State>,
    now_ms: Box<dyn Fn() -> u64 + Send + Sync>,
}

/// Where an episode stands before it is sent.
enum Start {
    Go {
        done: BTreeSet<String>,
        first_tried_ms: u64,
    },
    Settled,
    NotYet,
}

impl AlertOwner {
    /// The owner of the hub in `home`, with what it recorded there.
    pub(crate) fn open(home: &Path) -> Arc<Self> {
        Self::with_clock(home, Box::new(now_ms))
    }

    fn with_clock(home: &Path, now_ms: Box<dyn Fn() -> u64 + Send + Sync>) -> Arc<Self> {
        let path = home.join(FILE);
        let record = read(&path);
        Arc::new(Self {
            path,
            state: Mutex::new(State {
                record,
                closed: false,
                in_flight: HashSet::new(),
                rules: AlertRules::default(),
            }),
            now_ms,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Send `alert` to the paired phones that take its kind, once each.
    ///
    /// An alert of the hub's own watch is held when the person's rules hold
    /// it, given what the watch knows of the agent (`facts`). The screen
    /// applied the rules before it asked.
    pub(crate) async fn raise(
        self: &Arc<Self>,
        registry: Arc<DeviceRegistry>,
        push: Arc<PushService>,
        alert: Alert,
        from: Producer,
        facts: AgentFacts,
    ) -> Raised {
        let event_id = alert.event_id.clone();
        if event_id.is_empty() || event_id.len() > MAX_EVENT_ID_BYTES {
            return Raised::Failed("Invalid notification event identity".into());
        }
        if from == Producer::Watch {
            let rules = self.state().rules;
            if let Some(held) = held_by_rules(&alert.occasion, facts, rules) {
                self.settle(&event_id).await;
                return Raised::Held(held);
            }
        }
        let now = (self.now_ms)();
        let (done, first_tried_ms) = match self.start(&event_id, now) {
            Start::Go {
                done,
                first_tried_ms,
            } => (done, first_tried_ms),
            Start::Settled => return Raised::AlreadySent,
            Start::NotYet => return Raised::Failed("Not yet time to try again".into()),
        };
        let _flight = Flight {
            owner: Arc::clone(self),
            event_id: event_id.clone(),
        };
        let kind = alert.occasion.kind();
        let takers = match registry.load() {
            Ok(devices) => devices
                .into_iter()
                .filter(|device| device.push.as_ref().is_some_and(|s| s.accepts(kind)))
                .map(|device| device.device_id)
                .collect::<Vec<_>>(),
            Err(error) => return Raised::Failed(error.to_string()),
        };
        if takers.is_empty() {
            self.settle(&event_id).await;
            return Raised::NoPhone;
        }
        let stale = kind == PushKind::Done
            && first_tried_ms + TURN_FINISHED_LIFETIME_MS <= now
            && first_tried_ms != now;
        let to_try: HashSet<String> = takers
            .iter()
            .filter(|id| !done.contains(*id))
            .cloned()
            .collect();
        if to_try.is_empty() || stale {
            self.settle(&event_id).await;
            return Raised::AlreadySent;
        }
        let delivered = match push::deliver_alert(
            registry,
            push,
            alert.push_event(),
            alert.provider(),
            Some(to_try),
        )
        .await
        {
            Ok(delivered) => delivered,
            Err(why) => return Raised::Failed(why),
        };
        let phones = delivered
            .iter()
            .filter(|(_, delivery)| *delivery == Delivery::Delivered)
            .count();
        let failure = delivered.iter().find_map(|(_, delivery)| match delivery {
            Delivery::Refused(why) | Delivery::Later { why, .. } => Some(why.clone()),
            Delivery::Delivered | Delivery::Retired => None,
        });
        let settled_now: Vec<String> = delivered
            .iter()
            .filter(|(_, delivery)| delivery.settled())
            .map(|(device, _)| device.clone())
            .collect();
        let retry_after = delivered.iter().find_map(|(_, delivery)| match delivery {
            Delivery::Later { retry_after, .. } => Some(*retry_after),
            _ => None,
        });
        self.record(move |record| {
            let waiting = record.pending.entry(event_id.clone()).or_default();
            if waiting.first_tried_ms == 0 {
                waiting.first_tried_ms = now;
            }
            waiting.done.extend(done);
            waiting.done.extend(settled_now);
            if takers.iter().all(|id| waiting.done.contains(id)) {
                record.settle(&event_id);
                return;
            }
            waiting.tries += 1;
            let backoff =
                (FIRST_RETRY_MS << waiting.tries.min(16).saturating_sub(1)).min(LONGEST_RETRY_MS);
            let asked = retry_after
                .flatten()
                .map(|wait| u64::try_from(wait.as_millis()).unwrap_or(u64::MAX));
            waiting.not_before_ms = now.saturating_add(asked.unwrap_or(backoff));
            *record = std::mem::take(record).capped();
        })
        .await;
        failure.map_or(Raised::Sent { phones }, Raised::Failed)
    }

    /// Whether `event_id` may be sent now, and what of it is done.
    fn start(&self, event_id: &str, now: u64) -> Start {
        let mut state = self.state();
        if state.record.sent.iter().any(|sent| sent == event_id)
            || !state.in_flight.insert(event_id.to_string())
        {
            return Start::Settled;
        }
        match state.record.pending.get(event_id) {
            Some(waiting) if waiting.not_before_ms > now => {
                state.in_flight.remove(event_id);
                Start::NotYet
            }
            Some(waiting) => Start::Go {
                done: waiting.done.clone(),
                first_tried_ms: waiting.first_tried_ms,
            },
            None => Start::Go {
                done: BTreeSet::new(),
                first_tried_ms: now,
            },
        }
    }

    /// Record `event_id` as dealt with for every phone.
    async fn settle(self: &Arc<Self>, event_id: &str) {
        let event_id = event_id.to_string();
        self.record(move |record| record.settle(&event_id)).await;
    }

    /// Change the record, and write it while this backend holds the lock.
    async fn record(self: &Arc<Self>, change: impl FnOnce(&mut Record) + Send + 'static) {
        let owner = Arc::clone(self);
        let written = tokio::task::spawn_blocking(move || {
            let mut state = owner.state();
            change(&mut state.record);
            if state.closed {
                return;
            }
            if let Err(error) = private_record::write(&owner.path, &state.record) {
                eprintln!("[phone-hub] Could not record the phone alerts: {error}");
            }
        })
        .await;
        if written.is_err() {
            eprintln!("[phone-hub] Could not record the phone alerts");
        }
    }

    /// The hub's home is a new one: nothing was sent from it.
    pub(crate) fn home_is_new(&self) {
        let mut state = self.state();
        state.record = Record::empty();
    }

    /// The host lock goes: nothing more is written, whatever is still being
    /// sent. A send that ends later is sent again by the next host, under the
    /// same event id, which the service answers as a duplicate.
    pub(crate) fn close(&self) {
        self.state().closed = true;
    }
}

/// One episode being sent. It is not being sent once this is dropped.
struct Flight {
    owner: Arc<AlertOwner>,
    event_id: String,
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.owner.state().in_flight.remove(&self.event_id);
    }
}

/// The record in `path`. One that cannot be read is moved aside, so it is
/// never taken for no record at all, and the owner starts with an empty one.
fn read(path: &Path) -> Record {
    let unreadable = match private_record::read_bounded(path, MAX_FILE_BYTES) {
        Ok(None) => return Record::empty(),
        Ok(Some(bytes)) => match serde_json::from_slice::<Record>(&bytes) {
            Ok(record) if record.alerts_version == VERSION => return record.capped(),
            Ok(_) => "it has another version".to_string(),
            Err(error) => error.to_string(),
        },
        Err(error) => error.to_string(),
    };
    eprintln!("[phone-hub] The phone alert record is not readable ({unreadable}): set aside");
    set_aside(path);
    Record::empty()
}

fn set_aside(path: &Path) {
    let aside = (1..1000)
        .map(|number| path.with_extension(format!("json.unreadable-{number}")))
        .find(|aside| std::fs::symlink_metadata(aside).is_err());
    let moved = aside.map(|aside| std::fs::rename(path, aside));
    if !matches!(moved, Some(Ok(()))) {
        eprintln!("[phone-hub] Could not set the unreadable phone alert record aside");
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
#[path = "alerts_tests.rs"]
mod tests;
