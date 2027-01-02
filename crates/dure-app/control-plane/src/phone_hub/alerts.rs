use super::kept_file::Switch;
use super::reconcile_wakes::{OpenAlert, ReconcileWakes};
use crate::backend_log::event::{FileStep, OwnFile, SystemRefusal as _, own_file_failed};
use crate::backend_log::{self, record_file_failed};
use crate::private_record;
use dure_app::AgentIdV1;
use dure_hub_protocol::push::PushKind;
use dure_phone_hub::alerts::{
    AgentFacts, Alert, AlertRules, MAX_EVENT_ID_BYTES, Occasion, Producer, Raised, held_by_rules,
};
use dure_phone_hub::attention::{HEARD_WAITS, Heard};
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::push::{self, Delivery, PushService};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::oneshot;

/// The record, in the hub's home.
pub(crate) const FILE: &str = "alerts.json";
const VERSION: u32 = 1;
/// A record larger than this is not read.
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// How many settled episodes the record keeps, the newest.
const MAX_SENT: usize = 512;
/// How many agents the record keeps what the watch heard of, the newest by
/// their last change.
const MAX_AGENTS: usize = 512;
/// How long after the last host closed the record a new host still compares
/// everything with it: a backend replacing another.
const HANDOVER_MS: u64 = 60_000;
/// How many episodes may wait for a phone at once, the newest.
const MAX_PENDING: usize = 64;
/// A finished turn is news only while it is fresh: its push expires then.
pub(super) const TURN_FINISHED_LIFETIME_MS: u64 = 5 * 60 * 1000;
/// The waits before a phone the service did not take an episode for is
/// tried again: the first, and the longest they grow to.
const FIRST_RETRY_MS: u64 = 5_000;
const LONGEST_RETRY_MS: u64 = 5 * 60 * 1000;

/// How long after the `tries`th try that failed for now the next one waits.
pub(super) fn retry_wait_ms(tries: u32) -> u64 {
    (FIRST_RETRY_MS << tries.min(16).saturating_sub(1)).min(LONGEST_RETRY_MS)
}

/// What is on disk. A field added later has a default, so a build that
/// predates it reads the record under the same version.
#[derive(Default, Deserialize, Serialize)]
struct Record {
    alerts_version: u32,
    /// Written as the last host let the lock go: when the record last held
    /// everything its watch heard, in Unix milliseconds. A host that writes
    /// the record drops it, so one that stops without closing leaves none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    closed_at_ms: Option<u64>,
    /// The watch has what it compares with: it ended a complete pass on this
    /// record, or on one that replaced a record nobody could read. A record
    /// without it, as one a build before the watch wrote, is seeded.
    #[serde(default)]
    seeded: bool,
    /// The episodes every phone has dealt with, the oldest first.
    #[serde(default)]
    sent: VecDeque<String>,
    /// The episodes some phone is still to be sent.
    #[serde(default)]
    pending: BTreeMap<String, Waiting>,
    /// What the watch heard of each agent it reads, by the agent's phone key.
    #[serde(default)]
    agents: BTreeMap<String, AgentHeard>,
    /// [`Self::seeded`] for the chat agents, which the watch reads from their
    /// conversations since a later build: what they waited on then was told
    /// before, by the app.
    #[serde(default)]
    chats_seeded: bool,
    /// Written with `closed_at_ms`: it says as much of the chat agents.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    chats_current: bool,
    /// What the watch heard of each chat agent, by agent id. Apart from
    /// `agents`, so that neither source drops what the other heard.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    chats: BTreeMap<String, AgentHeard>,
    /// The person's rules, as the screen last told them. Off until a screen
    /// does.
    #[serde(default)]
    rules: AlertRules,
}

/// What the watch heard of one agent, in one epoch.
#[derive(Clone, Deserialize, Serialize)]
struct AgentHeard {
    epoch: String,
    turns: u64,
    /// The newest waits, the newest last.
    #[serde(default)]
    waits: Vec<String>,
    /// When it last changed, in Unix milliseconds.
    #[serde(default)]
    changed_ms: u64,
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
        for agents in [&mut self.agents, &mut self.chats] {
            for heard in agents.values_mut() {
                let extra = heard.waits.len().saturating_sub(HEARD_WAITS);
                heard.waits.drain(..extra);
            }
            if agents.len() > MAX_AGENTS {
                let mut newest: Vec<(u64, String)> = agents
                    .iter()
                    .map(|(key, heard)| (heard.changed_ms, key.clone()))
                    .collect();
                newest.sort_unstable_by(|left, right| right.cmp(left));
                for (_, key) in newest.split_off(MAX_AGENTS) {
                    agents.remove(&key);
                }
            }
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

/// Which runtime an agent of the hub's own runs on. The watch reads each from
/// a source of its own, and the record keeps them apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Runtime {
    /// In a terminal, under its Hmux session.
    Terminal,
    /// On chat, under its agent id.
    Chat,
}

impl Record {
    fn heard(&self, runtime: Runtime) -> &BTreeMap<String, AgentHeard> {
        match runtime {
            Runtime::Terminal => &self.agents,
            Runtime::Chat => &self.chats,
        }
    }

    fn heard_mut(&mut self, runtime: Runtime) -> &mut BTreeMap<String, AgentHeard> {
        match runtime {
            Runtime::Terminal => &mut self.agents,
            Runtime::Chat => &mut self.chats,
        }
    }
}

/// Whether the record is there for a phone ([`AlertOwner::tend`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum There {
    /// Nobody said yet, and what the last host recorded is not read.
    Unread,
    Kept,
    /// No phone may come: nothing is written. `owed`: the file could not be
    /// deleted, and is not read before it is.
    Gone {
        owed: bool,
    },
}

struct State {
    record: Record,
    there: There,
    /// After the host lock went: nothing more is written.
    closed: bool,
    /// The episodes being sent now.
    in_flight: HashSet<String>,
    /// The record is on disk: it was read there, or written since.
    on_disk: bool,
    /// What the watch heard changed since the record was last written.
    unwritten: bool,
    /// The record is not `seeded`, or the home is new: what is pending was
    /// told before, by the app.
    seed: bool,
    /// When the record last held everything the watch heard, in Unix
    /// milliseconds: as the last host closed it, then as the watch here ends
    /// each complete pass.
    current_at_ms: Option<u64>,
    look: Look,
    /// `seed` for the chat agents.
    chats_seed: bool,
    /// The record holds everything the watch heard of the chat agents: it
    /// did as the last host closed it, or the watch here went through them.
    chats_current: bool,
    chats_look: Look,
    /// The watch ended a complete pass here and has not stopped since.
    watching: bool,
    /// Who waits for the watch's next look at a phone key
    /// (`PhoneHubService::let_the_watch_look`).
    awaiting: HashMap<String, Vec<oneshot::Sender<()>>>,
    /// The notices being sent, and those dealt with lately, in memory only.
    notices: notices::Notices,
    /// The phones that got each alert lately, in memory only.
    told: told::Told,
}

/// How the watch compares an agent the first time it reads it after it
/// started reading here, by how current the record is (#1246 S3 design 7.2).
/// Ordered by how much it tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum FirstLook {
    /// What it shows is heard and nothing is told: the watch never ended a
    /// complete pass on the record.
    Seed,
    /// A wait the record does not hold is told, however late, and the turn
    /// count is taken as it is, since a finished turn is news only while
    /// fresh: the record is older, or could not be read.
    WaitsOnly,
    /// With what the record holds of it, if anything: the last host closed
    /// the record just now, or the agent is new.
    Record,
}

/// The watch's first look at agents since it started reading here, by
/// agent: the session an agent is bound to may change meanwhile, or be
/// unreadable in a pass.
#[derive(Default)]
struct Look {
    /// Until the watch ends its first complete pass since it started: how it
    /// first compares an agent it has not heard.
    pending: Option<FirstLook>,
    /// Until then, the agents it heard.
    heard: BTreeSet<AgentIdV1>,
    /// The agents a complete pass listed before the watch heard them, still
    /// owed their first look. A later start of the watch only lowers it.
    owed: BTreeMap<AgentIdV1, FirstLook>,
}

/// What one pass of the watch went through.
#[derive(Default)]
pub(crate) struct WatchPass {
    /// The sessions the agents it listed are bound to now: their phone keys.
    pub(crate) bound: BTreeSet<String>,
    /// Every agent it listed, with those whose binding could not be read.
    pub(crate) agents: BTreeSet<AgentIdV1>,
    /// Some listed agent's binding could not be read, so which sessions are
    /// bound now is not known in full.
    pub(crate) binding_unread: bool,
}

impl Look {
    /// The watch starts reading, and an agent it has not heard is first
    /// compared as `kind`.
    fn start(&mut self, kind: FirstLook) {
        self.pending = Some(kind);
        self.heard.clear();
        for owed in self.owed.values_mut() {
            *owed = (*owed).min(kind);
        }
    }

    fn of(&self, agent: &AgentIdV1) -> FirstLook {
        if let Some(owed) = self.owed.get(agent) {
            return *owed;
        }
        match self.pending {
            Some(kind) if !self.heard.contains(agent) => kind,
            _ => FirstLook::Record,
        }
    }

    fn heard(&mut self, agent: &AgentIdV1) {
        self.owed.remove(agent);
        if self.pending.is_some() {
            self.heard.insert(agent.clone());
        }
    }

    /// A complete pass listed `agents`: the first look is owed to those
    /// the watch has not heard yet, and to no agent closed since.
    fn end_pass(&mut self, agents: &BTreeSet<AgentIdV1>) {
        if let Some(kind) = self.pending.take() {
            let heard = std::mem::take(&mut self.heard);
            if kind != FirstLook::Record {
                for agent in agents.difference(&heard) {
                    self.owed.entry(agent.clone()).or_insert(kind);
                }
            }
        }
        self.owed.retain(|agent, _| agents.contains(agent));
    }

    /// Whether every agent is compared with the record.
    fn owes_nothing(&self) -> bool {
        self.owed.is_empty() && self.pending.is_none_or(|kind| kind == FirstLook::Record)
    }
}

/// How the record was found when this host opened it.
#[derive(PartialEq, Eq)]
enum Found {
    Absent,
    SetAside,
    Read,
}

impl State {
    fn forget_choices(&mut self) {
        self.record.rules = AlertRules::default();
    }

    /// Nothing was sent to the phones that come from now on, and the watch seeds
    /// what it compares with. The person's choices stay.
    fn begin_again(&mut self) {
        self.record = Record {
            rules: self.record.rules,
            ..Record::empty()
        };
        self.on_disk = false;
        self.unwritten = false;
        self.seed = true;
        self.current_at_ms = None;
        self.look = Look::default();
        self.look.start(FirstLook::Seed);
        self.chats_seed = true;
        self.chats_current = false;
        self.chats_look = Look::default();
        self.chats_look.start(FirstLook::Seed);
    }
}

/// The one owner of phone alerts while this backend holds the host lock (#1246 S3).
///
/// Every alert leaves through [`AlertOwner::raise`], whoever raised it: the
/// desktop's screen through `phone_hub.alert`, and the hub's own watch. The
/// owner applies the person's rules to the watch's alerts, sends each episode
/// once to each phone, and tries again only the phones the service did not
/// take it for.
///
/// What it dealt with is recorded in the hub's home ([`FILE`]), written only
/// while this backend holds the host lock, so a backend that starts again, or
/// replaces this one, does not send it again. So is what the hub's own watch
/// heard of each agent it reads (`watch.rs`): how the record was found decides
/// how the watch first compares an agent ([`FirstLook`]). So are the person's
/// rules the screen last told, which hold while no screen is attached.
///
/// A notice (`dure notify`) leaves through [`AlertOwner::raise_notice`]
/// instead, and nothing of it is recorded (`alert_notices.rs`).
pub(crate) struct AlertOwner {
    path: PathBuf,
    state: Mutex<State>,
    now_ms: Box<dyn Fn() -> u64 + Send + Sync>,
    /// The notices being sent at once (`alert_notices.rs`).
    notice_sends: Arc<tokio::sync::Semaphore>,
    /// An alert reached a phone, or is no longer being sent
    /// (`alert_told.rs`).
    landed: tokio::sync::Notify,
    /// Optional background wake tracker notified on `Delivery::Delivered` (#5689).
    wakes: Option<Arc<ReconcileWakes>>,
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
    /// The owner of the hub in `home`. It reads what is recorded there once it
    /// hears that a phone may come ([`Self::tend`]).
    #[cfg(test)]
    pub(crate) fn new(home: &Path) -> Arc<Self> {
        Self::with_clock(home, Box::new(now_ms))
    }

    /// Like [`Self::new`], notifying `wakes` whenever an alert reaches a phone
    /// (`Delivery::Delivered`).
    pub(crate) fn with_wakes(home: &Path, wakes: Arc<ReconcileWakes>) -> Arc<Self> {
        Self::with_clock_and_wakes(home, Box::new(now_ms), Some(wakes))
    }

    #[cfg(test)]
    fn with_clock(home: &Path, now_ms: Box<dyn Fn() -> u64 + Send + Sync>) -> Arc<Self> {
        Self::with_clock_and_wakes(home, now_ms, None)
    }

    fn with_clock_and_wakes(
        home: &Path,
        now_ms: Box<dyn Fn() -> u64 + Send + Sync>,
        wakes: Option<Arc<ReconcileWakes>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            path: home.join(FILE),
            state: Mutex::new(State {
                record: Record::empty(),
                there: There::Unread,
                closed: false,
                in_flight: HashSet::new(),
                on_disk: false,
                unwritten: false,
                seed: true,
                current_at_ms: None,
                look: Look::default(),
                chats_seed: true,
                chats_current: false,
                chats_look: Look::default(),
                watching: false,
                awaiting: HashMap::new(),
                notices: notices::Notices::default(),
                told: told::Told::default(),
            }),
            now_ms,
            notice_sends: notices::sends(),
            landed: tokio::sync::Notify::new(),
            wakes,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Whether a phone may come, as the hub says it at its own pace (#2485).
    /// While one may, what is dealt with is recorded for the next host. Once
    /// none may, the record is deleted, and a phone that comes later begins as
    /// in a new home: what is told before it came is not told to it. While the
    /// home can't be read nothing changes.
    ///
    /// The person's choices stay in memory while whoever told them is still
    /// there (`told_here`, until [`Self::screen_left`]), and are recorded again
    /// with the next phone.
    pub(super) fn tend(&self, switch: Switch, told_here: bool) {
        let mut state = self.state();
        if state.closed {
            return;
        }
        match (switch, state.there) {
            (Switch::Unknown, _) | (Switch::On, There::Kept) => {}
            (Switch::On, There::Unread) => {
                state.there = There::Kept;
                self.recall(&mut state);
            }
            (Switch::On, There::Gone { owed }) => {
                state.there = There::Kept;
                // Nothing here reads what could not be deleted: it is replaced.
                if owed && self.delete().is_err() {
                    state.unwritten = true;
                    self.write(&mut state);
                } else {
                    self.write_choices(&mut state);
                }
            }
            (Switch::Off, there) => {
                if !matches!(there, There::Gone { .. }) {
                    state.begin_again();
                }
                if there == (There::Gone { owed: false }) {
                    return;
                }
                if !told_here {
                    state.forget_choices();
                }
                let deleted = self.delete();
                if let Err(error) = &deleted {
                    record_file_failed(OwnFile::PhoneAlerts, FileStep::Remove, error);
                }
                state.there = There::Gone {
                    owed: deleted.is_err(),
                };
            }
        }
    }

    /// Goes by what the last host recorded.
    fn recall(&self, state: &mut State) {
        let (mut record, found) = read(&self.path);
        state.current_at_ms = record.closed_at_ms.take();
        state.chats_current = std::mem::take(&mut record.chats_current);
        state.on_disk = found == Found::Read;
        if found == Found::SetAside {
            // A record nobody could read is not no record, for the next host
            // either: it compares too.
            record.seeded = true;
            record.chats_seeded = true;
        }
        state.seed = !record.seeded;
        state.chats_seed = !record.chats_seeded;
        state.record = record;
        if found == Found::SetAside {
            self.write(state);
        }
    }

    /// The screen left. Without a phone nobody goes by what it told.
    pub(super) fn screen_left(&self) {
        let mut state = self.state();
        if matches!(state.there, There::Gone { .. }) {
            state.forget_choices();
        }
    }

    /// Deletes the record, those set aside as unreadable and what a crash left
    /// of one being written. What can't be deleted is emptied where that can be
    /// done: the next host does not know that it had to go.
    fn delete(&self) -> std::io::Result<()> {
        // What is there is another's, as for the other files kept for phones.
        if let Some(home) = self.path.parent()
            && !super::kept_file::is_own_folder(home)?
        {
            return Ok(());
        }
        let mut deleted = Ok(());
        let mut gone = |path: &Path| match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                let _ = super::kept_file::empty(path);
                deleted = Err(error);
            }
            _ => {}
        };
        gone(&self.path);
        let beside = self.path.parent().map(std::fs::read_dir);
        for entry in beside.into_iter().flatten().flatten().flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("alerts.json.unreadable-") || name.starts_with("alerts.tmp-") {
                gone(&entry.path());
            }
        }
        deleted
    }

    /// Send `alert` to the paired phones that take its kind, once each, but
    /// those in `told_by_host`, by device id, which have it already from the
    /// agent's own Host (#2247).
    ///
    /// An alert of the hub's own watch is held when the person's rules hold
    /// it, given what the watch knows of the agent (`facts`). It is not
    /// recorded as sent: the watch hears it, so it does not raise it again,
    /// while the screen, which applied the person's rules before it asked,
    /// may still send it.
    pub(crate) async fn raise(
        self: &Arc<Self>,
        registry: Arc<DeviceRegistry>,
        push: Arc<PushService>,
        alert: Alert,
        from: Producer,
        facts: AgentFacts,
        told_by_host: &[String],
    ) -> Raised {
        let event_id = alert.event_id.clone();
        if event_id.is_empty() || event_id.len() > MAX_EVENT_ID_BYTES {
            return Raised::Failed("Invalid notification event identity".into());
        }
        if matches!(alert.occasion, Occasion::Notice(_)) {
            return Raised::Failed("A notice is sent within its own budget".into());
        }
        // Only the holder of the host lock raises on its own; the next host
        // reads the agents again.
        if from == Producer::Watch && self.state().closed {
            return Raised::NotHosted;
        }
        if from == Producer::Watch {
            let rules = self.state().record.rules;
            if let Some(held) = held_by_rules(&alert.occasion, facts, rules) {
                return Raised::Held(held);
            }
        }
        let now = (self.now_ms)();
        let (mut done, first_tried_ms) = match self.start(&event_id, now) {
            Start::Go {
                done,
                first_tried_ms,
            } => (done, first_tried_ms),
            Start::Settled => return Raised::AlreadySent,
            Start::NotYet => return Raised::Failed("Not yet time to try again".into()),
        };
        done.extend(told_by_host.iter().cloned());
        let _flight = Flight {
            owner: Arc::clone(self),
            event_id: event_id.clone(),
        };
        let kind = alert.occasion.kind();
        let wanting = match registry.load() {
            Ok(devices) => devices
                .into_iter()
                .filter(|device| device.push.as_ref().is_some_and(|s| s.accepts(kind)))
                .collect::<Vec<_>>(),
            Err(error) => return Raised::Failed(error.to_string()),
        };
        if wanting.is_empty() {
            self.settle(&event_id).await;
            return Raised::NoPhone;
        }
        let takers: Vec<String> = wanting
            .iter()
            .map(|device| device.device_id.clone())
            .collect();
        // With no service at all, sending refuses each phone for good.
        let not_taken: HashSet<String> = wanting
            .into_iter()
            .filter(|device| device.alerted().is_none() && push.configured())
            .map(|device| device.device_id)
            .collect();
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
        let (later, to_try): (HashSet<String>, HashSet<String>) =
            to_try.into_iter().partition(|id| not_taken.contains(id));
        let mut delivered = match push::deliver_alert(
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
        self.note_told(&event_id, &delivered);
        if let Some(wakes) = &self.wakes
            && let Some(open) = OpenAlert::from_alert(&alert, from)
        {
            let reached: Vec<String> = delivered
                .iter()
                .filter(|(_, delivery)| *delivery == Delivery::Delivered)
                .map(|(phone, _)| phone.clone())
                .collect();
            wakes.record_delivered(open, &reached);
        }
        // The service has not taken these, so nothing is asked of it. They
        // are tried again as if it had not answered: an episode still open
        // once it takes one is told then, and a finished turn gets old.
        delivered.extend(later.into_iter().map(|id| (id, Delivery::not_taken())));
        let phones = delivered
            .iter()
            .filter(|(_, delivery)| *delivery == Delivery::Delivered)
            .count();
        let failure = delivered
            .iter()
            .find_map(|(_, delivery)| delivery.failure())
            .map(str::to_owned);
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
            let backoff = retry_wait_ms(waiting.tries);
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
            owner.write(&mut state);
        })
        .await;
        if written.is_err() {
            backend_log::record(own_file_failed(OwnFile::PhoneAlerts, FileStep::Write, None));
        }
    }

    /// Write the record while this backend holds the lock.
    fn write(&self, state: &mut State) {
        if state.closed || state.there != There::Kept {
            return;
        }
        match private_record::write(&self.path, &state.record) {
            Ok(()) => {
                state.on_disk = true;
                state.unwritten = false;
            }
            Err(error) => record_file_failed(OwnFile::PhoneAlerts, FileStep::Write, &error),
        }
    }

    /// The person's rules as the screen last told them.
    pub(crate) fn rules(&self) -> AlertRules {
        self.state().record.rules
    }

    /// The screen told the person's rules (`FromScreen::AlertRules`). They
    /// hold from now on, also once the screen leaves, and are written at
    /// once for the next host in this home. A write that fails is the
    /// watch's to write again, as what it heard is. Called under the screen
    /// link's lock, which waits for the write: only when a rule changed.
    pub(crate) fn follow_rules(&self, rules: AlertRules) {
        let mut state = self.state();
        if state.record.rules == rules {
            return;
        }
        state.record.rules = rules;
        state.unwritten = true;
        self.write(&mut state);
    }

    /// A computer told a full Host's own hub the person's rules
    /// (`phone_hub.alert_rules`, #2247): they hold until it tells others, and
    /// are written at once, as a screen's are.
    pub(crate) fn follow_choices(&self, rules: AlertRules) {
        let mut state = self.state();
        if state.record.rules == rules {
            return;
        }
        state.record.rules = rules;
        state.unwritten = true;
        self.write(&mut state);
    }

    /// A record holding the person's choices is written at once: a screen that
    /// tells the same rules again writes nothing.
    fn write_choices(&self, state: &mut State) {
        if state.record.rules != AlertRules::default() {
            state.unwritten = true;
            self.write(state);
        }
    }

    /// The host lock goes: nothing more is written, whatever is still being
    /// sent. A send that ends later is sent again by the next host, under the
    /// same event id, which the service answers as a duplicate.
    ///
    /// In the hub's own home (`keep`), a record on disk is written first with
    /// what the watch heard and, unless some agent is still owed its first
    /// look, when the record last held all of it, so the next host can tell a
    /// handover from a crash.
    pub(crate) fn close(&self, keep: bool) {
        let mut state = self.state();
        if keep && state.on_disk && !state.closed {
            state.record.closed_at_ms = state.current_at_ms.filter(|_| state.look.owes_nothing());
            state.record.chats_current = state.chats_current && state.chats_look.owes_nothing();
            if let Err(error) = private_record::write(&self.path, &state.record) {
                record_file_failed(OwnFile::PhoneAlerts, FileStep::Write, &error);
            }
        }
        state.closed = true;
    }

    /// The watch starts reading here: each agent it has not heard is owed a
    /// first look, by how current the record is now. One still owed it from
    /// an earlier start keeps the lesser.
    pub(crate) fn watch_starts(&self) {
        let now = (self.now_ms)();
        let mut state = self.state();
        let handed_over = state
            .current_at_ms
            .is_some_and(|at| now.saturating_sub(at) <= HANDOVER_MS);
        let kind = |seed: bool, current: bool| match (seed, current) {
            (true, _) => FirstLook::Seed,
            (false, true) => FirstLook::Record,
            (false, false) => FirstLook::WaitsOnly,
        };
        let terminals = kind(state.seed, handed_over);
        let chats = kind(state.chats_seed, handed_over && state.chats_current);
        state.look.start(terminals);
        state.chats_look.start(chats);
    }

    /// Whether the watch runs here: it ended a complete pass and has not
    /// stopped since. Only then may the hub hold the screen's alerts for it.
    pub(crate) fn watch_runs(&self) -> bool {
        self.state().watching
    }

    /// Learn when the watch next looked at `key`. Asked before that look can
    /// happen, and given up as the answer is dropped.
    pub(crate) fn await_look<'a>(&'a self, key: &'a str) -> AwaitedLook<'a> {
        let (sender, looked) = oneshot::channel();
        self.state()
            .awaiting
            .entry(key.to_owned())
            .or_default()
            .push(sender);
        AwaitedLook {
            owner: self,
            key,
            looked,
        }
    }

    /// Forgets those no longer waiting for a look at `key`.
    fn stop_awaiting(&self, key: &str) {
        let mut state = self.state();
        if let Some(waiting) = state.awaiting.get_mut(key) {
            waiting.retain(|sender| !sender.is_closed());
            if waiting.is_empty() {
                state.awaiting.remove(key);
            }
        }
    }

    /// The watch looked at `key`: it raised what was due, or found nothing
    /// to raise.
    pub(crate) fn looked(&self, key: &str) {
        let waiting = self.state().awaiting.remove(key);
        for sender in waiting.into_iter().flatten() {
            let _ = sender.send(());
        }
    }

    /// Writes what the watch heard now. An episode the person's rules held
    /// back is not recorded as sent, so what keeps it from being raised again
    /// after a crash is the record of what was heard.
    pub(crate) async fn keep_heard(self: &Arc<Self>) {
        if self.state().unwritten {
            self.record(|_| {}).await;
        }
    }

    /// The watch stopped: the screen's alerts go out again.
    pub(crate) fn watch_stops(&self) {
        self.state().watching = false;
    }

    /// How the watch compares `agent` now.
    pub(crate) fn first_look(&self, runtime: Runtime, agent: &AgentIdV1) -> FirstLook {
        let state = self.state();
        match runtime {
            Runtime::Terminal => state.look.of(agent),
            Runtime::Chat => state.chats_look.of(agent),
        }
    }

    /// What the watch heard of the agent `key`.
    pub(crate) fn heard(&self, runtime: Runtime, key: &str) -> Option<Heard> {
        let state = self.state();
        state.record.heard(runtime).get(key).map(|heard| Heard {
            epoch: heard.epoch.clone(),
            turns: heard.turns,
            waits: heard.waits.clone(),
        })
    }

    /// The watch heard `heard` of `agent`, under its phone key. It is written
    /// with the record's next change, or as the pass ends.
    pub(crate) fn hear(&self, runtime: Runtime, key: &str, agent: &AgentIdV1, heard: Heard) {
        let now = (self.now_ms)();
        let mut state = self.state();
        match runtime {
            Runtime::Terminal => state.look.heard(agent),
            Runtime::Chat => state.chats_look.heard(agent),
        }
        let same = state.record.heard(runtime).get(key).is_some_and(|known| {
            known.epoch == heard.epoch && known.turns == heard.turns && known.waits == heard.waits
        });
        if same {
            return;
        }
        let Heard {
            epoch,
            turns,
            waits,
        } = heard;
        state.record.heard_mut(runtime).insert(
            key.to_string(),
            AgentHeard {
                epoch,
                turns,
                waits,
                changed_ms: now,
            },
        );
        state.unwritten = true;
    }

    /// Whether `event_id` was raised here and some phone is still to be sent
    /// it.
    pub(crate) fn is_pending(&self, event_id: &str) -> bool {
        self.state().record.pending.contains_key(event_id)
    }

    /// Whether every phone has dealt with `event_id`.
    pub(crate) fn was_sent(&self, event_id: &str) -> bool {
        self.state().record.sent.iter().any(|sent| sent == event_id)
    }

    /// The watch ended `pass`. A complete one says the watch runs, drops
    /// what was heard of a session no listed agent is
    /// bound to now, and ends the first look of every agent it listed. A
    /// Host that did not answer keeps what was heard of its agent, and a
    /// binding that could not be read keeps everything.
    pub(crate) async fn end_pass(self: &Arc<Self>, complete: bool, pass: WatchPass) {
        {
            let now = (self.now_ms)();
            let mut state = self.state();
            if complete {
                let before = state.record.agents.len();
                if !pass.binding_unread {
                    state
                        .record
                        .agents
                        .retain(|key, _| pass.bound.contains(key));
                }
                if state.record.agents.len() != before {
                    state.unwritten = true;
                }
                state.look.end_pass(&pass.agents);
                if !state.record.seeded {
                    state.record.seeded = true;
                    state.unwritten = true;
                }
                state.seed = false;
                state.current_at_ms = Some(now);
                state.watching = true;
            }
            state.record = std::mem::take(&mut state.record).capped();
            if !state.unwritten {
                return;
            }
        }
        self.record(|_| {}).await;
    }
}

/// What the chat agents' feed listed at once.
#[derive(Debug)]
pub(crate) struct ListedChats {
    pub(crate) agents: BTreeSet<AgentIdV1>,
    /// No chat agent was left out.
    pub(crate) complete: bool,
}

/// The chat agents' side of the record.
impl AlertOwner {
    /// The watch went through every chat agent `listed` held. It ends the
    /// first look of them all, and drops what was heard of an agent a
    /// complete list does not hold.
    pub(crate) async fn end_chats(self: &Arc<Self>, listed: ListedChats) {
        {
            let mut state = self.state();
            if listed.complete {
                let before = state.record.chats.len();
                let here: HashSet<&str> = listed.agents.iter().map(AgentIdV1::as_str).collect();
                state
                    .record
                    .chats
                    .retain(|key, _| here.contains(key.as_str()));
                state.unwritten |= state.record.chats.len() != before;
            }
            state.chats_look.end_pass(&listed.agents);
            state.unwritten |= !state.record.chats_seeded;
            state.record.chats_seeded = true;
            state.chats_seed = false;
            state.chats_current = true;
        }
        self.keep_heard().await;
    }

    /// Whether the watch went through the chat agents since it started.
    #[cfg(test)]
    pub(crate) fn went_through_the_chats(&self) -> bool {
        self.state().chats_look.pending.is_none()
    }

    /// The watch saw `agent`, which does not run now: there is nothing to hear
    /// of it, and its first look is over.
    pub(crate) fn chat_rests(&self, agent: &AgentIdV1) {
        self.state().chats_look.heard(agent);
    }

    /// `agent` left the chat runtime. Should it come back, it is new there.
    pub(crate) fn chat_left(&self, agent: &AgentIdV1) {
        let mut state = self.state();
        let heard = state.record.chats.remove(agent.as_str());
        state.unwritten |= heard.is_some();
    }
}

/// Someone waiting for the watch's next look at `key`. However the wait ends,
/// nothing of it stays.
pub(crate) struct AwaitedLook<'a> {
    owner: &'a AlertOwner,
    key: &'a str,
    looked: oneshot::Receiver<()>,
}

impl AwaitedLook<'_> {
    /// Once the watch looked, or never will here.
    pub(crate) async fn looked(&mut self) {
        let _ = (&mut self.looked).await;
    }
}

impl Drop for AwaitedLook<'_> {
    fn drop(&mut self) {
        self.looked.close();
        self.owner.stop_awaiting(self.key);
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
        self.owner.landed.notify_waiters();
    }
}

/// The record in `path`, and how it was found. One that cannot be read is
/// moved aside, so it is never taken for no record at all, and the owner
/// starts with an empty one.
fn read(path: &Path) -> (Record, Found) {
    let errno = match private_record::read_bounded(path, MAX_FILE_BYTES) {
        Ok(None) => return (Record::empty(), Found::Absent),
        Ok(Some(bytes)) => match serde_json::from_slice::<Record>(&bytes) {
            Ok(record) if record.alerts_version == VERSION => {
                return (record.capped(), Found::Read);
            }
            // Of another version, or damaged.
            Ok(_) | Err(_) => None,
        },
        Err(error) => error.system_code(),
    };
    backend_log::record(own_file_failed(OwnFile::PhoneAlerts, FileStep::Read, errno));
    set_aside(path);
    (Record::empty(), Found::SetAside)
}

/// Where the `number`th unreadable record beside `path` is set aside.
fn aside(path: &Path, number: u32) -> PathBuf {
    path.with_extension(format!("json.unreadable-{number}"))
}

fn set_aside(path: &Path) {
    let aside = (1..1000)
        .map(|number| aside(path, number))
        .find(|aside| std::fs::symlink_metadata(aside).is_err());
    let errno = match aside.map(|aside| std::fs::rename(path, aside)) {
        Some(Ok(())) => return,
        Some(Err(error)) => error.system_code(),
        None => None,
    };
    backend_log::record(own_file_failed(
        OwnFile::PhoneAlerts,
        FileStep::SetAside,
        errno,
    ));
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

#[path = "alert_notices.rs"]
mod notices;
#[path = "alert_told.rs"]
mod told;
