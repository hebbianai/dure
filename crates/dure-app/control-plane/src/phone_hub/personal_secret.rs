//! `team.personal_secret` (#2843): a password, key or code the person gives
//! one of this backend's agents. The command gets it; the
//! agent never reads it.
//!
//! - `run`, from the agent: with a value held for that agent, name, command
//!   and folder, the value, handed to the calling process. Otherwise the
//!   secret's card is kept in the agent's direct conversation with the
//!   person, as `dure notify` keeps a message, and nothing waits for it.
//! - `give`, from the person: the value is held here, in memory only, and
//!   this backend says on the card that it was given. `takeBack` drops it,
//!   and `held` says what became of each card given.
//! - `used`, from the agent: a receipt from an older CLI. It changes nothing.
//!
//! **Who may fetch a held value.** A process that reached this backend over
//! this computer's socket, as its user, whose parents include the root
//! process of the named agent's own Hmux session as Hmux started it,
//! and that matches the requested command, name and folder or the label
//! the person offered to this agent before a request. A
//! process outside that session is refused whatever agent it names, and so
//! is one given the same process ID after the one that connected. The
//! operation is served only on this computer's socket, never through the
//! phone hub, and nothing logs its body. Its other requests are the
//! person's, which any process of the person's may send over that socket
//! as it may `team.personal_command`; the SSH gateway relays bytes to it
//! too, so the app sends no give to a server's backend (#2843 PR 2b).
//!
//! Only a timed offer permits repeated releases. Every value goes on take-back,
//! at its deadline, or when this backend stops. A value the app kept for the
//! project (#4625) carries its entry's random ID here, in memory only, so that
//! forgetting the entry ends every release of it. No answer names that ID.
//! One timer, running
//! while any value is held, ends each at its time; nothing fetches a value
//! past its time meanwhile.

#[cfg(test)]
use std::collections::HashMap;
mod answer;
mod offer;
pub(super) mod phone;
mod waiting;
use dure_hub_protocol::secret::{self as protocol, Refusal as SecretRefusal};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dure_backend_client::local_stream::LocalStream;
use hmux_client::ProcessDescriptor;

use dure_app::{AgentIdV1, AgentTimelineStore as _, DomainStore as _};
use dure_backend_client::wipe_bytes;
use dure_team::ask::{AskResponse, AskState, Question};
use dure_team::id::{AgentRef, ClientId, ResourceId};
use serde::de::{Deserializer, Visitor};
use serde::{Deserialize, de};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::notices::{self, Sender};
use super::personal_ops::{here, opened, personal_error, withdraw_removed};
use crate::agent_spawn_parent_claim::{CurrentBinding, current_binding};
use crate::caller_agent_claim::CallerAgentClaimV1;
use crate::team::{Decided, Said};
use crate::workflow_launch::started_hosts::Generation;
use crate::{BackendDispatchError, ServiceState};

pub(crate) const OPERATION: &str = "team.personal_secret";
/// What a backend that serves [`OPERATION`] advertises.
pub(crate) const CAPABILITY: &str = "team.personal_secret.v1";
pub(crate) const UNTIL: &str = "agent_secret.until.v1";
pub(crate) const SEND_FIRST_UNTIL: &str = "agent_secret.send_first_until.v1";
pub(crate) const SEND_FIRST: &str = "agent_secret.send_first.v1";
pub(crate) const RELEASE_ONCE: &str = "agent_secret.release_once.v1";
/// Names the agent's project, and ends each value given from one kept entry.
pub(crate) const KEPT: &str = "agent_secret.kept.v1";

/// How long a given value lasts: an hour from the give (#2843).
const LASTS_MS: i64 = 60 * 60 * 1000;
/// The most given cards remembered, what became of each included.
const MOST_KEPT: usize = 64;
/// Waiting values share this budget across all sources.
const MOST_PER_AGENT: usize = 8;
/// The most ended entries remembered, so that a late give of one is refused.
const MOST_ENDED_ENTRIES: usize = 1024;

/// What the card's message says to whoever cannot draw the card: Dure's
/// words, which invite nothing to be typed back.
const ASKS: &str = "Asks for a password, key or code for one command. \
Give it in Dure's Work screen on this computer.";

/// A value received for a card. Nothing shows it: it has no `Debug`,
/// `Display` or `Serialize`, and its bytes are zeroed when it goes.
pub(crate) struct Secret(Vec<u8>);

impl Secret {
    fn new(text: &str) -> Self {
        Self(text.as_bytes().to_vec())
    }

    fn text(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl Secret {
    fn wipe(&mut self) {
        wipe_bytes(&mut self.0);
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.wipe();
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Text;
        impl Visitor<'_> for Text {
            type Value = Secret;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a string")
            }
            fn visit_str<E: de::Error>(self, text: &str) -> Result<Secret, E> {
                Ok(Secret::new(text))
            }
        }
        deserializer.deserialize_str(Text)
    }
}

use dure_team_sqlite::SecretEnd as Ended;

/// A card the person gave, with its value while it lasts.
struct Given {
    message: ResourceId,
    conversation: ResourceId,
    seq: u64,
    agent: AgentRef,
    label: String,
    source: protocol::Source,
    purpose: Purpose,
    given_at_ms: i64,
    deadline: Option<waiting::Deadline>,
    record_end: Option<waiting::OnEnd>,
    /// The kept entry it was given from.
    entry: Option<EntryId>,
    state: Holding,
}

/// The app's random ID of an entry it kept. Replacing a value makes a new one.
#[derive(Clone, Deserialize, Eq, PartialEq)]
#[serde(try_from = "String")]
pub(super) struct EntryId(String);

impl TryFrom<String> for EntryId {
    type Error = &'static str;
    fn try_from(id: String) -> Result<Self, Self::Error> {
        let hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        (id.len() == 32 && id.bytes().all(hex))
            .then_some(Self(id))
            .ok_or("entry")
    }
}

enum Purpose {
    Asked {
        name: String,
        command: String,
        folder: String,
    },
    Offered,
}

enum HeldValue {
    Desktop(Secret),
    Timed(waiting::Pages),
    Phone(protocol::SecretValue),
}

impl HeldValue {
    fn text(&self) -> &str {
        match self {
            Self::Desktop(value) => value.text(),
            Self::Timed(value) => value.text(),
            Self::Phone(value) => value.text(),
        }
    }
}

impl From<Secret> for HeldValue {
    fn from(value: Secret) -> Self {
        Self::Desktop(value)
    }
}

enum Repeat {
    Pending,
    Gone,
    Same,
    Different,
}

enum Holding {
    Pending(ClientId),
    Ready(HeldValue),
    Releasing,
    Ended(Ended, i64),
}

impl Given {
    fn is(&self, conversation: &ResourceId, seq: u64) -> bool {
        &self.conversation == conversation && self.seq == seq
    }

    fn active(&self) -> bool {
        matches!(self.state, Holding::Pending(_) | Holding::Ready(_))
    }

    fn end(&mut self, how: Ended, at_ms: i64) -> waiting::Receipt {
        let mut write = None;
        if self.active() {
            self.state = Holding::Ended(how, at_ms);
            write = self.record_end.take().map(|record| record(how, at_ms));
        }
        waiting::Receipt(write)
    }

    fn until_ms(&self) -> i64 {
        self.deadline
            .map_or_else(|| self.given_at_ms.saturating_add(LASTS_MS), |d| d.at_ms)
    }

    fn left_ms(&self, now: i64, elapsed: Duration) -> i64 {
        let wall = self.until_ms().saturating_sub(now);
        self.deadline.map_or(wall, |d| wall.min(d.left_ms(elapsed)))
    }

    fn status(&self) -> Option<Value> {
        let ended = match self.state {
            Holding::Pending(_) | Holding::Releasing => return None,
            Holding::Ready(_) => None,
            Holding::Ended(how, at_ms) => Some((how, at_ms)),
        };
        let mut card = card_status(self.seq, self.given_at_ms, ended);
        if self.deadline.is_some() {
            card["untilMs"] = json!(self.until_ms());
            card["timed"] = json!(true);
        }
        Some(card)
    }
}

fn card_status(seq: u64, given_at_ms: i64, ended: Option<(Ended, i64)>) -> Value {
    let mut card = json!({
        "seq": seq, "givenAtMs": given_at_ms,
        "untilMs": given_at_ms.saturating_add(LASTS_MS),
        "state": ended.map_or("held", |(how, _)| how.name()),
    });
    if let Some((_, at_ms)) = ended {
        card["endedAtMs"] = json!(at_ms);
    }
    card
}

/// What a test puts in place of this computer: its clock, each agent's
/// session root, and each process's parent. A test that gives parents
/// names made-up processes, whose starts are not read.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestComputer {
    pub(crate) now_ms: Option<i64>,
    pub(crate) elapsed: Option<Duration>,
    /// How long a phone's request has, in place of the product's budget.
    pub(crate) phone_budget: Option<Duration>,
    pub(crate) pause_lookup: Option<Arc<tokio::sync::Barrier>>,
    pub(crate) pause_install: Option<Arc<tokio::sync::Barrier>>,
    pub(crate) pause_use: Option<Arc<tokio::sync::Barrier>>,
    pub(crate) pause_give: Option<Arc<tokio::sync::Barrier>>,
    pub(crate) roots: HashMap<String, ProcessDescriptor>,
    pub(crate) parents: Option<HashMap<u32, u32>>,
}

/// The process at the other end of this computer's socket as it connected:
/// its ID and its start, so that a process given the same ID later is not
/// taken for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Peer(pub(crate) ProcessDescriptor);

/// The process that connected over `stream`, as the kernel names it. Where
/// the kernel gives a pidfd of it, it is read through that: then one that
/// has ended is none, whichever process has its pid now.
pub(crate) fn peer_of(stream: &LocalStream) -> Option<Peer> {
    dure_backend_client::peer::request_process(stream).map(Peer)
}

/// Whether this build serves [`OPERATION`]: it advertises it once Dure's
/// Work screen draws the card (#2843).
pub(crate) fn served() -> bool {
    crate::control_plane_capabilities()
        .iter()
        .any(|capability| capability == CAPABILITY)
}

/// The values this backend holds, and what became of each card given.
#[derive(Clone, Default)]
pub(crate) struct Secrets(Arc<Held>);

#[derive(Default)]
struct Held {
    kept: Mutex<Vec<Given>>,
    /// Whether [`time_up`] runs: set and cleared only under `kept`'s lock.
    timer: AtomicBool,
    earlier: tokio::sync::Notify,
    /// Entries forgotten or replaced. Written under `kept`'s lock, and read there
    /// when a value goes in; the check before a release needs only its own.
    ended_entries: Mutex<std::collections::VecDeque<EntryId>>,
    #[cfg(test)]
    test: Mutex<TestComputer>,
    #[cfg(test)]
    timers_started: std::sync::atomic::AtomicUsize,
}

impl Held {
    fn now_ms(&self) -> i64 {
        #[cfg(test)]
        if let Some(now_ms) = lock(&self.test).now_ms {
            return now_ms;
        }
        (crate::team::system_clock())()
    }

    fn elapsed(&self) -> Duration {
        #[cfg(test)]
        if let Some(elapsed) = lock(&self.test).elapsed {
            return elapsed;
        }
        crate::boot_clock::since_boot()
    }

    /// The cards remembered, with what is past its time ended.
    fn kept(&self) -> (std::sync::MutexGuard<'_, Vec<Given>>, i64) {
        let mut kept = lock(&self.kept);
        let now_ms = self.now_ms();
        let elapsed = self.elapsed();
        for given in kept
            .iter_mut()
            .filter(|given| given.left_ms(now_ms, elapsed) <= 0)
        {
            given.end(Ended::TimeUp, given.until_ms());
        }
        (kept, now_ms)
    }
}

/// How often the timer looks at the clock: the wall clock goes on while
/// the computer sleeps, and a timer's does not.
const TIME_UP_STEP: Duration = Duration::from_secs(60);

/// Ends each held value at its time, though nothing asks for it then. One
/// runs while any value is held, and ends with the last one.
async fn time_up(held: Arc<Held>) {
    loop {
        let left_ms = {
            let (kept, now_ms) = held.kept();
            let elapsed = held.elapsed();
            let soonest = kept
                .iter()
                .filter(|it| it.active())
                .map(|it| it.left_ms(now_ms, elapsed))
                .min();
            let Some(left) = soonest else {
                held.timer.store(false, Ordering::Relaxed);
                return;
            };
            left
        };
        let left = Duration::from_millis(u64::try_from(left_ms).unwrap_or(0));
        tokio::select! {
            _ = tokio::time::sleep(left.min(TIME_UP_STEP)) => {},
            _ = held.earlier.notified() => {},
        }
    }
}

/// A pending give or release. Forget its reserved slot on cancellation
/// or refusal. Only an accepted give leaves a value in the holder.
struct Slot {
    holder: Option<Secrets>,
    conversation: ResourceId,
    seq: u64,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(holder) = self.holder.take() {
            lock(&holder.0.kept).retain(|it| !it.is(&self.conversation, self.seq));
        }
    }
}

struct Release {
    slot: Slot,
    message: ResourceId,
    value: HeldValue,
    offered_command: Option<String>,
    deadline: Option<waiting::Deadline>,
    entry: Option<EntryId>,
    at_ms: i64,
}

enum Claim {
    Ask,
    Waiting(Value),
    Release(Release),
    TimedOffer { message: ResourceId, at_ms: i64 },
}

impl Secrets {
    fn notice_cutoff(&self) -> i64 {
        self.0.now_ms().saturating_sub(waiting::MAX_MS)
    }

    #[cfg(test)]
    pub(crate) fn test(&self) -> std::sync::MutexGuard<'_, TestComputer> {
        lock(&self.0.test)
    }

    #[cfg(test)]
    async fn pause(
        &self,
        point: impl FnOnce(&mut TestComputer) -> Option<Arc<tokio::sync::Barrier>>,
    ) {
        let pause = point(&mut self.test());
        if let Some(pause) = pause {
            pause.wait().await;
            pause.wait().await;
        }
    }

    fn room(kept: &[Given], agent: &AgentRef) -> bool {
        let busy = kept
            .iter()
            .filter(|it| !matches!(it.state, Holding::Ended(..)));
        busy.clone().count() < MOST_KEPT
            && busy.filter(|it| &it.agent == agent).count() < MOST_PER_AGENT
    }

    /// Reserve a slot before asking the host. No value enters it yet.
    fn reserve(&self, mut given: Given) -> Result<Slot, SecretRefusal> {
        let (mut kept, now_ms) = self.0.kept();
        if kept.iter().any(|it| it.is(&given.conversation, given.seq)) {
            return Err(SecretRefusal::SettledCard);
        }
        if given
            .entry
            .as_ref()
            .is_some_and(|entry| self.entry_ended(entry))
        {
            return Err(SecretRefusal::SettledCard);
        }
        if !Self::room(&kept, &given.agent) {
            return Err(SecretRefusal::NoRoom);
        }
        if kept.iter().any(|it| {
            !matches!(it.state, Holding::Ended(..))
                && it.agent == given.agent
                && it.label == given.label
                && (matches!(it.purpose, Purpose::Offered)
                    || matches!(given.purpose, Purpose::Offered))
        }) {
            return Err(SecretRefusal::LabelUnavailable);
        }
        if kept.len() >= MOST_KEPT {
            let ended = kept
                .iter()
                .position(|it| matches!(it.state, Holding::Ended(..)));
            kept.remove(ended.ok_or(SecretRefusal::NoRoom)?);
        }
        given.given_at_ms = now_ms;
        let slot = Slot {
            holder: Some(self.clone()),
            conversation: given.conversation.clone(),
            seq: given.seq,
        };
        kept.push(given);
        Ok(slot)
    }

    fn accept(&self, mut slot: Slot, value: impl Into<HeldValue>) -> Option<Value> {
        let (mut kept, _) = self.0.kept();
        if !self.0.timer.swap(true, Ordering::Relaxed) {
            #[cfg(test)]
            self.0.timers_started.fetch_add(1, Ordering::Relaxed);
            tokio::spawn(time_up(Arc::clone(&self.0)));
        } else {
            // The new answer can expire before the current sleep ends.
            self.0.earlier.notify_one();
        }
        let given = kept
            .iter_mut()
            .find(|it| it.is(&slot.conversation, slot.seq))?;
        if matches!(given.state, Holding::Pending(_)) {
            let value = value.into();
            given.state = Holding::Ready(if given.deadline.is_some() {
                waiting::Pages::new(value.text())
                    .map(HeldValue::Timed)
                    .unwrap_or(value)
            } else {
                value
            });
        }
        slot.holder = None;
        given.status()
    }

    fn repeat(
        &self,
        conversation: &ResourceId,
        seq: u64,
        agent: &str,
        label: Option<&str>,
        deadline_ms: Option<i64>,
        value: &str,
    ) -> Repeat {
        let (kept, _) = self.0.kept();
        let Some(it) = kept.iter().find(|it| it.is(conversation, seq)) else {
            return Repeat::Gone;
        };
        let held = match &it.state {
            Holding::Pending(_) => return Repeat::Pending,
            Holding::Ready(held) => held,
            Holding::Releasing | Holding::Ended(..) => return Repeat::Gone,
        };
        let purpose = match &it.purpose {
            Purpose::Asked { .. } => label.is_none(),
            Purpose::Offered => label == Some(it.label.as_str()),
        };
        if purpose
            && it.deadline.map(|d| d.at_ms) == deadline_ms
            && it.agent.as_str() == agent
            && held.text() == value
        {
            Repeat::Same
        } else {
            Repeat::Different
        }
    }

    #[cfg(test)]
    pub(crate) fn slot_count(&self) -> usize {
        self.0.kept().0.len()
    }

    /// A workspace can reopen without a backend restart. Direct a live
    /// wait's eventual end to the newly opened store.
    pub(super) fn waiting(
        &self,
        message: &ResourceId,
        opened: &crate::team::Opened,
    ) -> crate::team::SecretState {
        use crate::team::SecretState;
        let (mut kept, _) = self.0.kept();
        let Some(card) = kept.iter_mut().find(|it| &it.message == message) else {
            return SecretState::Unknown;
        };
        if let Holding::Ended(how, at) = card.state {
            return SecretState::Ended(how, at);
        }
        if card.active() {
            card.record_end = Some(waiting::recorder(opened)(message.clone()));
        }
        SecretState::Held
    }

    pub(crate) fn holds(&self, conversation: &ResourceId, seq: u64) -> bool {
        self.0.kept().0.iter().any(|it| it.is(conversation, seq))
    }

    /// Once takes ownership here. A timed offer stays in place until
    /// delivery so each request is checked against the same live card.
    fn claim(
        &self,
        run: &Run,
        agent: &AgentRef,
        required: &[String],
    ) -> Result<Claim, &'static str> {
        let (mut kept, at_ms) = self.0.kept();
        let mut matching = kept.iter_mut().filter(|it| {
            !matches!(it.state, Holding::Ended(..))
                && &it.agent == agent
                && match &it.purpose {
                    Purpose::Asked {
                        name,
                        command,
                        folder,
                    } => name == &run.name && command == &run.command && folder == &run.folder,
                    Purpose::Offered => it.label == run.label,
                }
        });
        let Some(it) = matching.next() else {
            return Ok(Claim::Ask);
        };
        if matching.next().is_some() {
            return Err("settled");
        }
        let offered = matches!(it.purpose, Purpose::Offered);
        if offered {
            // Older CLIs print the reason code verbatim and assume any
            // release is the last. Refuse before recording a use.
            if it.deadline.is_some() && !required.iter().any(|it| it == SEND_FIRST_UNTIL) {
                return Err("dure_cli_too_old_update_dure");
            }
            if !required.iter().any(|it| it == SEND_FIRST) {
                return Err("unsupported");
            }
            if !protocol::command_ok(&run.name, &run.command, &run.folder)
                || !dure_team::ask::variable_name(&run.name)
                || dure_team::redact::holds_known_key(&run.command)
                || matches!(&it.state,Holding::Ready(value) if run.command.contains(value.text()))
            {
                return Err("invalid_input");
            }
        }
        if matches!(it.state, Holding::Pending(_)) {
            return Ok(Claim::Waiting(
                json!({ "conversation": it.conversation, "seq": it.seq, "same": true }),
            ));
        }
        if offered && it.deadline.is_some() {
            return Ok(Claim::TimedOffer {
                message: it.message.clone(),
                at_ms,
            });
        }
        let Holding::Ready(value) = std::mem::replace(&mut it.state, Holding::Releasing) else {
            return Err("settled");
        };
        Ok(Claim::Release(Release {
            slot: Slot {
                holder: Some(self.clone()),
                conversation: it.conversation.clone(),
                seq: it.seq,
            },
            message: it.message.clone(),
            offered_command: offered.then(|| run.command.clone()),
            deadline: it.deadline,
            entry: it.entry.clone(),
            value,
            at_ms,
        }))
    }

    fn deliver_offer(
        &self,
        message: ResourceId,
        agent: &AgentRef,
    ) -> Result<Value, BackendDispatchError> {
        let (kept, _) = self.0.kept();
        let item = kept
            .iter()
            .find(|it| it.message == message && &it.agent == agent)
            .ok_or_else(|| refused("settled"))?;
        let Holding::Ready(value) = &item.state else {
            return Err(refused("settled"));
        };
        Ok(json!({"schemaVersion":1,"value":value.text(),"card":{
            "conversation":item.conversation,"seq":item.seq,"untilMs":item.until_ms()
        }}))
    }

    pub(super) fn take_back(
        &self,
        conversation: &ResourceId,
        seq: u64,
    ) -> Option<waiting::Receipt> {
        let (mut kept, now_ms) = self.0.kept();
        kept.iter_mut()
            .find(|it| it.is(conversation, seq) && it.active())
            .map(|it| it.end(Ended::TakenBack, now_ms))
    }

    /// Ends every value held for `agent`.
    fn take_back_all(&self, agent: &AgentRef) {
        let (mut kept, now_ms) = self.0.kept();
        for given in kept.iter_mut().filter(|it| &it.agent == agent) {
            given.end(Ended::TakenBack, now_ms);
        }
    }

    fn entry_ended(&self, entry: &EntryId) -> bool {
        lock(&self.0.ended_entries).contains(entry)
    }

    /// Ends every value given from `entry`, one still being given included, and
    /// refuses any later give of it.
    fn end_entry(&self, entry: EntryId) -> Vec<waiting::Receipt> {
        let (mut kept, now_ms) = self.0.kept();
        let ended = kept
            .iter_mut()
            .filter(|it| it.entry.as_ref() == Some(&entry) && it.active())
            .map(|it| it.end(Ended::TakenBack, now_ms))
            .collect();
        let mut entries = lock(&self.0.ended_entries);
        if !entries.contains(&entry) {
            if entries.len() >= MOST_ENDED_ENTRIES {
                entries.pop_front();
            }
            entries.push_back(entry);
        }
        ended
    }

    fn cards_in(&self, conversation: &ResourceId, seq: Option<u64>) -> Vec<Value> {
        let (kept, _) = self.0.kept();
        kept.iter()
            .filter(|it| {
                matches!(it.purpose, Purpose::Asked { .. })
                    && &it.conversation == conversation
                    && seq.is_none_or(|seq| it.seq == seq)
            })
            .filter_map(|it| {
                let mut card = it.status()?;
                if seq.is_some()
                    && matches!(it.state, Holding::Ready(_))
                    && let protocol::Source::Phone { name } = &it.source
                {
                    card["phoneName"] = json!(name);
                }
                Some(card)
            })
            .collect()
    }

    /// Whether `peer` runs in `agent`'s own session: it is still the
    /// process that connected, and the session's root process, as Hmux
    /// started it in the agent's pane, is it or one of its parents.
    async fn of_the_agent(
        &self,
        state: &ServiceState,
        agent: &Sender,
        peer: Option<&Peer>,
    ) -> Result<ProcessDescriptor, &'static str> {
        let peer = peer.ok_or("not_the_agent")?.0.clone();
        let root = session_root(state, agent).await?;
        #[cfg(test)]
        let parents = self.test().parents.clone();
        #[cfg(test)]
        if let Some(parents) = parents {
            let descended = descends(peer.process_id, root.process_id, &parents);
            return descended.then_some(root).ok_or("not_the_agent");
        }
        let (descended, root) = tokio::task::spawn_blocking(move || {
            descends_exactly(&peer, &root).map(|yes| (yes, root))
        })
        .await
        .map_err(|_| "processes_unreadable")??;
        descended.then_some(root).ok_or("not_the_agent")
    }
}

/// The most parents a walk reads: a terminal session is never this deep.
const MOST_PARENTS: usize = 64;

/// Whether `root` is exactly `peer` or one of its parents, each read from
/// the OS one at a time with its start, and `peer` the process that
/// connected both before the walk and once it is done.
fn descends_exactly(
    peer: &ProcessDescriptor,
    root: &ProcessDescriptor,
) -> Result<bool, &'static str> {
    // The process that connected, not one given its ID since.
    let connected = || hmux_client::exact_local_process_generation(peer.process_id).ok();
    if connected().as_ref() != Some(peer) {
        return Ok(false);
    }
    let mut at = peer.clone();
    let mut found = false;
    for _ in 0..MOST_PARENTS {
        if at == *root {
            found = true;
            break;
        }
        match crate::held_process::parent_of(&at).map_err(|_| "processes_unreadable")? {
            Some(parent) => at = parent,
            None => break,
        }
    }
    Ok(found && connected().as_ref() == Some(peer))
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether `root` is `process` or one of its parents in `parents`: a
/// test's made-up processes.
#[cfg(test)]
fn descends(process: u32, root: u32, parents: &HashMap<u32, u32>) -> bool {
    let mut at = process;
    for _ in 0..=parents.len() {
        if at == root {
            return true;
        }
        match parents.get(&at) {
            Some(&parent) if parent != at && parent != 0 => at = parent,
            _ => return false,
        }
    }
    false
}

/// Only the active runtime can name the Chat session for this binding.
/// A recorded relay can populate a session listing but cannot authorize a run.
async fn chat_generation(state: &ServiceState, agent: &AgentIdV1) -> Option<Generation> {
    let binding = state
        .store
        .agent_interaction_for_agent(agent)
        .await
        .ok()??;
    if binding.agent_id != *agent {
        return None;
    }
    state
        .structured_runtimes
        .resolve(&binding.provider_id)?
        .live_generation(&binding)
        .await
        .ok()?
}

/// The current session selects a proof. Only a Host the backend started for
/// this agent or received in a verified handover can supply that proof.
async fn session_root(
    state: &ServiceState,
    agent: &Sender,
) -> Result<ProcessDescriptor, &'static str> {
    #[cfg(test)]
    if let Some(root) = secrets(state)
        .test()
        .roots
        .get(agent.agent_id.as_str())
        .cloned()
    {
        return Ok(root);
    }
    let generation = match current_binding(state, &agent.agent_id).await {
        CurrentBinding::Terminal(session) => {
            let authority = state
                .store
                .agent_checkpoint_binding_authority(&agent.agent_id)
                .await
                .ok()
                .flatten()
                .ok_or("not_in_a_terminal")?;
            Generation::new(
                &session.workspace_id,
                &session.session_id,
                &authority.host_instance_id,
                &authority.terminal_epoch,
            )
        }
        CurrentBinding::Chat if cfg!(any(target_os = "linux", target_os = "macos")) => {
            chat_generation(state, &agent.agent_id)
                .await
                .ok_or("started_before")?
        }
        _ => return Err("not_in_a_terminal"),
    };
    state
        .credential_aware_workflow_launcher
        .started_host(agent.agent_id.as_str(), &generation)
        .ok_or("started_before")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u16,
    #[serde(default)]
    run: Option<Run>,
    #[serde(default)]
    used: Option<Used>,
    #[serde(default)]
    give: Option<Give>,
    #[serde(default)]
    take_back: Option<CardRef>,
    #[serde(default)]
    held: Option<HeldIn>,
    preview: Option<offer::Preview>,
    send_first: Option<offer::SendFirst>,
    offer: Option<offer::Read>,
    notices: Option<bool>,
    told: Option<CardRef>,
    /// Beside a preview, a give or a send first of the app's.
    kept: Option<Kept>,
    end_kept: Option<EntryId>,
}

/// With a preview, `{}` asks for the agent's project. With a value, the give
/// holds only while the agent is still in `project`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Kept {
    project: Option<String>,
    entry: Option<EntryId>,
}

/// The name and project of `agent`, as this backend has them on record.
async fn recorded_project(state: &ServiceState, agent: &AgentRef) -> Option<(String, String)> {
    let claim = CallerAgentClaimV1 {
        agent_id: Some(AgentIdV1::new(agent.as_str()).ok()?),
        session: None,
    };
    let sender = notices::resolve(state, &claim).await?;
    let project = notices::project_of(state, &sender).await?;
    Some((sender.name, project))
}

/// The entry a value for `agent` comes from, if it is kept. Neither a kept
/// value nor one the person asked to keep is given to an agent that has left
/// the project it was meant for.
async fn kept_entry(
    state: &ServiceState,
    agent: &AgentRef,
    kept: Option<Kept>,
) -> Result<Option<EntryId>, SecretRefusal> {
    let Some(kept) = kept else { return Ok(None) };
    let project = recorded_project(state, agent)
        .await
        .map(|(_, project)| project);
    if kept.project.is_none() || kept.project != project {
        return Err(SecretRefusal::TargetUnavailable);
    }
    Ok(kept.entry)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Run {
    agent: CallerAgentClaimV1,
    name: String,
    label: String,
    command: String,
    folder: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Used {
    agent: CallerAgentClaimV1,
    conversation: ResourceId,
    seq: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Give {
    conversation: ResourceId,
    seq: u64,
    value: Secret,
    deadline_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CardRef {
    conversation: ResourceId,
    seq: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HeldIn {
    #[serde(default)]
    until: bool,
    conversation: ResourceId,
    seq: Option<u64>,
}

/// Serves one request that came over this computer's socket from `peer`.
/// A body that can't be read is refused without a word of it.
pub(crate) async fn dispatch(
    state: &ServiceState,
    peer: Option<&Peer>,
    body: &Value,
    request_id: &str,
    required: &[String],
) -> Result<Value, BackendDispatchError> {
    let request = Request::deserialize(body).map_err(|_| invalid("request"))?;
    // The app names one capability a request. A backend with this one has the rest.
    let keeps = required.iter().any(|it| it == KEPT);
    let timed_offer = keeps || required.iter().any(|it| it == SEND_FIRST_UNTIL);
    let send_first = keeps || required.iter().any(|it| it == SEND_FIRST);
    let timed = keeps || required.iter().any(|it| it == UNTIL);
    let actions = [
        request.notices.is_some(),
        request.told.is_some(),
        request.run.is_some(),
        request.used.is_some(),
        request.give.is_some(),
        request.held.is_some(),
        request.take_back.is_some(),
        request.preview.is_some(),
        request.offer.is_some(),
        request.send_first.is_some(),
        request.end_kept.is_some(),
    ];
    if request.schema_version != 1 || actions.into_iter().filter(|it| *it).count() != 1 {
        return Err(invalid("request"));
    }
    let takes_kept =
        request.preview.is_some() || request.give.is_some() || request.send_first.is_some();
    if (request.kept.is_some() && !(keeps && takes_kept)) || (request.end_kept.is_some() && !keeps)
    {
        return Err(invalid("request"));
    }
    if !timed
        && request
            .give
            .as_ref()
            .is_some_and(|give| give.deadline_ms.is_some())
    {
        return Err(invalid("request"));
    }
    match request {
        Request {
            notices: Some(true),
            ..
        } if timed => {
            let (opened, _) = opened(state, None).await?;
            let since = secrets(state).notice_cutoff();
            let notices = opened
                .secret_notices(since, MOST_KEPT)
                .await
                .map_err(personal_error)?;
            let notices = notices
                .into_iter()
                .map(|n| {
                    json!({
                        "conversation":n.conversation, "seq":n.seq, "agent":n.agent
                    })
                })
                .collect::<Vec<_>>();
            Ok(json!({"schemaVersion":1, "notices":notices}))
        }
        Request {
            told: Some(card), ..
        } if timed => {
            let (opened, _) = opened(state, None).await?;
            opened
                .told_secret_end(card.conversation, card.seq)
                .await
                .map_err(personal_error)?;
            Ok(json!({"schemaVersion":1}))
        }
        Request {
            end_kept: Some(entry),
            ..
        } => {
            let ended = secrets(state).end_entry(entry);
            state.phone_hub.personal_progress.invalidate();
            for receipt in ended {
                receipt.saved().await?;
            }
            Ok(json!({"schemaVersion":1, "ended":true}))
        }
        Request {
            preview: Some(check),
            kept,
            ..
        } if send_first => offer::preview(state, check, kept.is_some()).await,
        Request {
            send_first: Some(give),
            kept,
            ..
        } if timed_offer || (send_first && give.deadline_ms.is_none()) => {
            offer::give(state, give, kept, request_id).await
        }
        Request {
            offer: Some(card), ..
        } if timed_offer || (send_first && !card.until) => offer::read(state, card).await,
        Request { run: Some(run), .. } => run_command(state, peer, run, required).await,
        Request {
            used: Some(used), ..
        } => {
            let (agent, _) = the_agent(state, peer, &used.agent).await?;
            let agent = agent_ref(&agent)?;
            let (opened, home) = opened(state, None).await?;
            let card = opened
                .secret_card(&home, used.conversation.clone(), used.seq)
                .await
                .map_err(personal_error)?;
            let ended = card.is_some_and(|card| card.agent == agent)
                && opened
                    .used_secrets(used.conversation, Some(used.seq), 1)
                    .await
                    .map_err(personal_error)?
                    .iter()
                    .any(|it| it.seq == used.seq);
            Ok(json!({ "schemaVersion": 1, "used": ended }))
        }
        Request {
            give: Some(give),
            kept,
            ..
        } => answer::give_value(state, give, kept, request_id).await,
        Request {
            take_back: Some(card),
            ..
        } => {
            let taken =
                if let Some(receipt) = secrets(state).take_back(&card.conversation, card.seq) {
                    state.phone_hub.personal_progress.invalidate();
                    receipt.saved().await?
                } else {
                    false
                };
            Ok(json!({ "schemaVersion": 1, "takenBack": taken }))
        }
        Request {
            held: Some(held), ..
        } => {
            if held.seq.is_some()
                && !timed
                && !required.iter().any(|capability| capability == RELEASE_ONCE)
            {
                return Err(invalid("request"));
            }
            if held.until && (!timed || held.seq.is_none()) {
                return Err(invalid("request"));
            }
            let cards = card_states(state, held).await?;
            Ok(json!({ "schemaVersion": 1, "cards": cards }))
        }
        _ => Err(invalid("request")),
    }
}

fn timed_status(
    seq: u64,
    given: i64,
    wait: dure_team_sqlite::SecretWait,
    held: Option<Value>,
) -> Option<Value> {
    let mut card = match wait.end.zip(wait.ended_at_ms) {
        Some(end) => card_status(seq, given, Some(end)),
        None => held?,
    };
    card["untilMs"] = json!(wait.deadline_ms);
    card["timed"] = json!(true);
    Some(card)
}

/// Read the holder first. If a release committed between the two
/// snapshots, the durable time supersedes the earlier held state.
async fn card_states(
    state: &ServiceState,
    HeldIn {
        conversation,
        seq,
        until: timed,
    }: HeldIn,
) -> Result<Vec<Value>, BackendDispatchError> {
    let (opened, home) = opened(state, None).await?;
    if let Some(seq) = seq {
        opened
            .secret_card(&home, conversation.clone(), seq)
            .await
            .map_err(personal_error)?
            .ok_or_else(|| refused("not_a_card"))?;
    }
    let mut cards = secrets(state).cards_in(&conversation, seq);
    if timed
        && let Some(seq) = seq
        && let Some((wait, given)) = opened
            .secret_wait(conversation.clone(), seq)
            .await
            .map_err(personal_error)?
    {
        return Ok(timed_status(seq, given, wait, cards.pop())
            .into_iter()
            .collect());
    }
    let used = opened
        .used_secrets(conversation, seq, MOST_KEPT)
        .await
        .map_err(personal_error)?;
    cards.retain(|card| !used.iter().any(|it| card["seq"] == it.seq));
    cards.extend(
        used.into_iter()
            .map(|it| card_status(it.seq, it.given_at_ms, Some((Ended::Used, it.used_at_ms)))),
    );
    Ok(cards)
}

fn secrets(state: &ServiceState) -> &Secrets {
    &state.phone_hub.secrets
}

fn invalid(reason: &str) -> BackendDispatchError {
    // Refusal harm (data): a value with line breaks is not the one line the filter hides.
    BackendDispatchError::terminal("team_request_invalid")
        .with_details(json!({ "reasonCode": reason }))
}

fn refused(reason: &str) -> BackendDispatchError {
    // Refusal harm (access): a process outside the agent's own session would get the person's secret, or a second give would swap the value the card held.
    BackendDispatchError::terminal("team_refused").with_details(json!({ "reasonCode": reason }))
}

/// The answer to this operation anywhere but this computer's socket.
pub(crate) fn elsewhere() -> BackendDispatchError {
    refused("this_socket_only")
}

fn agent_ref(agent: &Sender) -> Result<AgentRef, BackendDispatchError> {
    AgentRef::new(agent.agent_id.as_str()).map_err(|_| refused("not_an_agent"))
}

/// The agent `claim` names, once the process that sent it is shown to run
/// in that agent's own session.
pub(crate) async fn the_agent(
    state: &ServiceState,
    peer: Option<&Peer>,
    claim: &CallerAgentClaimV1,
) -> Result<(Sender, ProcessDescriptor), BackendDispatchError> {
    if !claim.is_valid() {
        return Err(invalid("agent"));
    }
    let agent = notices::resolve(state, claim)
        .await
        .ok_or_else(|| refused("not_an_agent"))?;
    let root = secrets(state)
        .of_the_agent(state, &agent, peer)
        .await
        .map_err(refused)?;
    Ok((agent, root))
}

/// The agent's run: the value held for it, or its card asked for.
async fn run_command(
    state: &ServiceState,
    peer: Option<&Peer>,
    run: Run,
    required: &[String],
) -> Result<Value, BackendDispatchError> {
    let started = Instant::now();
    let (agent, root) = the_agent(state, peer, &run.agent).await?;
    let resolve_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let agent_ref = agent_ref(&agent)?;
    let (opened, home) = opened(state, None).await?;
    match secrets(state)
        .claim(&run, &agent_ref, required)
        .map_err(refused)?
    {
        Claim::TimedOffer { message, at_ms } => {
            opened
                .use_secret(message.clone(), at_ms, Some(run.command))
                .await
                .map_err(personal_error)?;
            state.phone_hub.personal_progress.invalidate();
            #[cfg(test)]
            secrets(state).pause(|test| test.pause_use.take()).await;
            let (current, current_root) = the_agent(state, peer, &run.agent).await?;
            if current.agent_id != agent.agent_id || current_root != root {
                return Err(refused("not_the_agent"));
            }
            return secrets(state).deliver_offer(message, &agent_ref);
        }
        Claim::Release(release) => {
            let result = opened
                .use_secret(
                    release.message.clone(),
                    release.at_ms,
                    release.offered_command,
                )
                .await;
            state.phone_hub.personal_progress.invalidate();
            result.map_err(personal_error)?;
            // A release is consumed at authorization, even if the store
            // takes so long that delivery must be withheld.
            if let Some(deadline) = release.deadline {
                deadline.check(&secrets(state).0).map_err(refused)?;
            }
            // Its entry was forgotten while the release was recorded.
            if release
                .entry
                .is_some_and(|entry| secrets(state).entry_ended(&entry))
            {
                return Err(refused("settled"));
            }
            let card =
                json!({ "conversation": release.slot.conversation, "seq": release.slot.seq });
            return Ok(json!({ "schemaVersion": 1, "value": release.value.text(), "card": card }));
        }
        Claim::Waiting(card) => return Ok(json!({ "schemaVersion": 1, "waiting": card })),
        Claim::Ask => {}
    }
    let open = opened
        .open_secret_cards(&home, agent_ref)
        .await
        .map_err(personal_error)?;
    if let Some((seq, card)) = open.into_iter().find(|(_, card)| card.name == run.name) {
        let same = card.command == run.command && card.folder == run.folder;
        let waiting = json!({ "conversation": card.conversation, "seq": seq, "same": same });
        return Ok(json!({ "schemaVersion": 1, "waiting": waiting }));
    }
    let question = Question {
        response: Some(AskResponse::Secret {
            label: run.label,
            name: run.name,
            command: run.command,
            folder: run.folder,
        }),
        ..Question::default()
    };
    let said = Said {
        text: ASKS.to_string(),
        attachments: Vec::new(),
        ask: Some(question),
        replaces: None,
        held: true,
    };
    let receipt = notices::from_agent(state, said, agent, started, resolve_ms).await?;
    let kept = &receipt["kept"];
    if kept.is_object() {
        let asked = json!({ "conversation": kept["conversation"], "seq": kept["seq"] });
        return Ok(json!({ "schemaVersion": 1, "asked": asked }));
    }
    Ok(json!({ "schemaVersion": 1, "notAsked": receipt }))
}

/// The person's give: held for its card, and said on it.
/// Takes back each value held for `agent`, which this backend removed: no
/// command of it fetches one any more.
pub(super) fn take_back_all(state: &ServiceState, agent: &AgentRef) {
    secrets(state).take_back_all(agent);
}

/// A transport retry has the same request id. A new submission has its own.
fn given_client_id(
    conversation: &ResourceId,
    seq: u64,
    request_id: &str,
) -> Result<ClientId, BackendDispatchError> {
    submission_id(
        "s",
        &format!("{}:{seq}:{request_id}", conversation.as_str()),
    )
}

fn submission_id(prefix: &str, key: &str) -> Result<ClientId, BackendDispatchError> {
    let digest = Sha256::digest(key);
    let hex: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    ClientId::new(format!("{prefix}-{hex}")).map_err(|_| invalid("card"))
}

/// What a phone is sent of a secret's card: that it is one, and where it
/// stands, so that the phone can say where it is given (#3487). Made anew
/// from these two alone, so nothing else a card holds, now or later, goes
/// with them. None for a state this build does not know.
fn card_for_phone(card: &Value) -> Option<Value> {
    let state = AskState::deserialize(card.get("state")?).ok()?;
    (state != AskState::Unknown)
        .then(|| json!({ "response": { "kind": "secret" }, "state": state }))
}

/// Puts [`card_for_phone`] in place of each secret's card in what is sent to
/// a phone, which gives no value (#2843). The message's own words stay.
pub(super) fn without_secret_cards(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            let secret = fields
                .get("ask")
                .and_then(|ask| ask.pointer("/response/kind"))
                .is_some_and(|kind| kind == "secret");
            if secret && let Some(card) = fields.remove("ask") {
                fields.extend(card_for_phone(&card).map(|card| ("ask".to_owned(), card)));
            }
            fields.values_mut().for_each(without_secret_cards);
        }
        Value::Array(items) => items.iter_mut().for_each(without_secret_cards),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_descends_from_its_parents_only() {
        let parents = HashMap::from([(30, 20), (20, 10), (10, 1), (40, 1)]);
        assert!(descends(30, 10, &parents));
        assert!(descends(10, 10, &parents));
        assert!(!descends(40, 10, &parents));
        assert!(!descends(10, 30, &parents));
        assert!(!descends(99, 10, &parents), "a process not in the table");
        let looped = HashMap::from([(5, 6), (6, 5)]);
        assert!(!descends(5, 7, &looped));
    }

    /// Each parent read from the OS: a child descends from this test, this
    /// test from no child, and a root that no longer holds its ID is none.
    #[test]
    fn a_child_descends_from_this_process_exactly() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .expect("a child");
        let exact = |process| hmux_client::exact_local_process_generation(process).expect("read");
        let (own, theirs) = (exact(std::process::id()), exact(child.id()));
        let stale = ProcessDescriptor {
            start_marker: format!("{}-earlier", own.start_marker),
            ..own.clone()
        };
        let answers = [
            descends_exactly(&theirs, &own),
            descends_exactly(&own, &theirs),
            descends_exactly(&theirs, &stale),
            descends_exactly(&own, &own),
            // A caller given the same ID later is nobody's.
            descends_exactly(&stale, &own),
        ];
        child.kill().expect("stopped");
        child.wait().expect("reaped");
        assert_eq!(
            answers,
            [Ok(true), Ok(false), Ok(false), Ok(true), Ok(false)]
        );
    }

    /// The root is the Host the runtime this backend ran started for the
    /// agent's session: a process under it is the agent's, read from the
    /// OS, and nobody else's session has it.
    #[test]
    fn a_process_under_the_host_started_for_the_agent_is_the_agents() {
        use crate::workflow_launch::CredentialAwareWorkflowSessionLauncher as _;
        use crate::workflow_launch::HmuxWorkflowSessionLauncher;
        use crate::workflow_launch::started_hosts::Generation;
        let launcher =
            HmuxWorkflowSessionLauncher::new("/nowhere/runtime".into(), "/nowhere".into());
        let exact = |process| hmux_client::exact_local_process_generation(process).expect("read");
        let host = exact(std::process::id());
        let generation = Generation::new("lead-workspace", "lead-session", "host-1", "1");
        launcher
            .started_hosts()
            .started(generation.clone(), host.clone());
        launcher.started_hosts().give("lead", &generation);
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .expect("a child");
        let command = exact(child.id());

        let root = launcher.started_host("lead", &generation);
        let under = root.as_ref().map(|root| descends_exactly(&command, root));
        let later = Generation::new("lead-workspace", "lead-session", "host-1", "2");
        let others = [
            launcher.started_host("other", &generation),
            launcher.started_host("lead", &later),
        ];
        child.kill().expect("stopped");
        child.wait().expect("reaped");
        assert_eq!(root, Some(host));
        assert_eq!(under, Some(Ok(true)));
        assert_eq!(others, [None, None]);
    }

    #[tokio::test]
    async fn a_clock_set_back_cannot_extend_an_answer() {
        let holder = Secrets::default();
        holder.test().now_ms = Some(1000);
        holder.test().elapsed = Some(Duration::from_secs(5));
        let limit = 1000 + 7 * 24 * LASTS_MS;
        assert!(waiting::Deadline::new(&holder.0, 1000).is_err());
        assert!(waiting::Deadline::new(&holder.0, limit + 1).is_err());
        assert!(waiting::Deadline::new(&holder.0, limit).is_ok());
        let mut card = given(4);
        let agent = card.agent.clone();
        card.deadline = Some(waiting::Deadline::new(&holder.0, 31000).unwrap());
        let slot = holder.reserve(card).unwrap();
        let status = holder.accept(slot, Secret::new("example")).unwrap();
        assert_eq!(status["untilMs"], 31000);
        holder.test().now_ms = Some(50);
        holder.test().elapsed = Some(Duration::from_secs(34));
        assert!(matches!(
            holder.0.kept().0[0].state,
            Holding::Ready(HeldValue::Timed(_))
        ));
        holder.test().elapsed = Some(Duration::from_secs(35));
        assert!(matches!(
            holder.claim(&its_run(), &agent, &[]),
            Ok(Claim::Ask)
        ));
    }

    #[tokio::test]
    async fn a_release_is_checked_again_after_the_commit() {
        let holder = Secrets::default();
        holder.test().now_ms = Some(1000);
        holder.test().elapsed = Some(Duration::from_secs(5));
        let mut card = given(4);
        let agent = card.agent.clone();
        card.deadline = Some(waiting::Deadline::new(&holder.0, 31000).unwrap());
        let slot = holder.reserve(card).unwrap();
        holder.accept(slot, Secret::new("example")).unwrap();
        let Ok(Claim::Release(release)) = holder.claim(&its_run(), &agent, &[]) else {
            panic!("expected release");
        };
        let deadline = release.deadline.unwrap();
        assert!(deadline.check(&holder.0).is_ok());
        holder.test().now_ms = Some(31000);
        assert!(deadline.check(&holder.0).is_err());
        holder.test().now_ms = Some(50);
        holder.test().elapsed = Some(Duration::from_secs(35));
        assert!(deadline.check(&holder.0).is_err());
    }

    fn given(seq: u64) -> Given {
        Given {
            message: ResourceId::new("msg-secret").unwrap(),
            conversation: ResourceId::new("cnv-secret").unwrap(),
            seq,
            agent: AgentRef::new("bot").unwrap(),
            label: "Key".into(),
            source: protocol::Source::Computer {},
            purpose: Purpose::Asked {
                name: "KEY".into(),
                command: "./deploy.sh".into(),
                folder: "/work".into(),
            },
            given_at_ms: 0,
            deadline: None,
            record_end: None,
            entry: None,
            state: Holding::Pending(ClientId::new("pending").unwrap()),
        }
    }

    #[tokio::test]
    async fn reservations_count_both_kinds_across_all_agents_and_reuse_ended_slots() {
        let holder = Secrets::default();
        for index in 0..MOST_KEPT {
            let mut card = given(index as u64 + 1);
            card.agent = AgentRef::new(format!("worker-{}", index / MOST_PER_AGENT)).unwrap();
            card.label = format!("label-{index}");
            if index % 2 == 0 {
                card.purpose = Purpose::Offered;
            }
            let slot = holder.reserve(card).unwrap();
            holder.accept(slot, Secret::new("sample")).unwrap();
        }
        assert_eq!(
            holder.reserve(given(100)).err(),
            Some(SecretRefusal::NoRoom)
        );
        let reusable = given(100);
        assert!(holder.take_back(&reusable.conversation, 1).is_some());
        assert!(holder.reserve(reusable).is_ok());
    }

    fn hold(secrets: &Secrets, seq: u64) {
        let slot = secrets.reserve(given(seq)).unwrap();
        secrets
            .accept(slot, Secret::new("tok-3141-marker"))
            .unwrap();
    }

    fn its_run() -> Run {
        serde_json::from_value(json!({
            "agent": { "agentId": "bot" }, "name": "KEY", "label": "Key",
            "command": "./deploy.sh", "folder": "/work",
        }))
        .unwrap()
    }

    /// The socket names the process at its other end as it connected:
    /// here, this test, dialing the backend's kind of socket, a path. A
    /// socket with no path names nobody.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_socket_names_the_process_that_connected_and_its_start() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("backend.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let _dialed = LocalStream::connect(&path).await.unwrap();
        let (accepted, _) = listener.accept().await.unwrap();
        let peer = peer_of(&accepted).expect("a peer");
        let own = hmux_client::exact_local_process_generation(std::process::id()).unwrap();
        assert_eq!(peer.0, own);
        let (unnamed, _theirs) = LocalStream::pair().unwrap();
        assert!(peer_of(&unnamed).is_none());
    }

    /// A given value is fetched only once the host took the give and the
    /// card says so.
    #[tokio::test]
    async fn a_value_is_fetched_only_once_its_card_says_it_was_given() {
        let secrets = Secrets::default();
        let agent = AgentRef::new("bot").unwrap();
        let slot = secrets.reserve(given(4)).unwrap();
        assert!(
            matches!(secrets.claim(&its_run(), &agent, &[]), Ok(Claim::Waiting(card)) if card["seq"] == 4)
        );
        secrets
            .accept(slot, Secret::new("tok-3141-marker"))
            .unwrap();
        let Claim::Release(release) = secrets.claim(&its_run(), &agent, &[]).unwrap() else {
            panic!("not released")
        };
        assert!(release.value.text() == "tok-3141-marker");
        assert_eq!(release.slot.seq, 4);
        assert!(matches!(
            secrets.claim(&its_run(), &agent, &[]),
            Err("settled")
        ));
        assert!(secrets.take_back(&release.slot.conversation, 4).is_none());
        assert_eq!(
            secrets.reserve(given(4)).err(),
            Some(SecretRefusal::SettledCard),
            "the first give counts"
        );
    }

    fn timer_runs(secrets: &Secrets) -> bool {
        secrets.0.timer.load(Ordering::Relaxed)
    }

    fn timers_started(secrets: &Secrets) -> usize {
        secrets.0.timers_started.load(Ordering::Relaxed)
    }

    /// A value past its hour is wiped though nothing reads it then, and
    /// a read refuses it by itself before the timer gets there.
    #[tokio::test(start_paused = true)]
    async fn a_value_past_its_hour_is_wiped_with_nothing_reading_it() {
        let secrets = Secrets::default();
        secrets.test().now_ms = Some(1_000);
        hold(&secrets, 4);

        tokio::task::yield_now().await;
        secrets.test().now_ms = Some(1_000 + LASTS_MS);
        {
            let kept = lock(&secrets.0.kept);
            assert!(
                matches!(kept[0].state, Holding::Ready(_)),
                "the timer has not looked yet"
            );
        }
        let agent = AgentRef::new("bot").unwrap();
        assert!(matches!(
            secrets.claim(&its_run(), &agent, &[]),
            Ok(Claim::Ask)
        ));

        let secrets = Secrets::default();
        secrets.test().now_ms = Some(1_000);
        hold(&secrets, 4);
        tokio::task::yield_now().await;
        secrets.test().now_ms = Some(1_000 + LASTS_MS);
        tokio::time::sleep(TIME_UP_STEP + Duration::from_secs(1)).await;
        let kept = lock(&secrets.0.kept);
        assert!(
            matches!(kept[0].state, Holding::Ended(Ended::TimeUp, at) if at == 1_000 + LASTS_MS)
        );
        drop(kept);
        assert!(!timer_runs(&secrets), "nothing is held");
    }

    #[tokio::test(start_paused = true)]
    async fn an_earlier_answer_wakes_the_existing_timer() {
        let secrets = Secrets::default();
        secrets.test().now_ms = Some(1_000);
        hold(&secrets, 4);
        tokio::task::yield_now().await;
        let mut short = given(5);
        short.deadline = Some(waiting::Deadline::new(&secrets.0, 3_000).unwrap());
        let slot = secrets.reserve(short).unwrap();
        secrets.accept(slot, Secret::new("example")).unwrap();
        tokio::task::yield_now().await;
        secrets.test().now_ms = Some(3_000);
        tokio::time::sleep(Duration::from_secs(3)).await;
        let kept = lock(&secrets.0.kept);
        assert!(matches!(kept[0].state, Holding::Ready(_)));
        assert!(matches!(
            kept[1].state,
            Holding::Ended(Ended::TimeUp, 3_000)
        ));
        assert_eq!(timers_started(&secrets), 1);
    }

    /// No timer runs while nothing is held; one runs for all held values,
    /// and ends when the last is used or taken back.
    #[tokio::test(start_paused = true)]
    async fn one_timer_runs_while_a_value_is_held_and_ends_with_the_last() {
        let secrets = Secrets::default();
        let conversation = ResourceId::new("cnv-secret").unwrap();
        tokio::time::sleep(TIME_UP_STEP).await;
        assert!(!timer_runs(&secrets));
        assert_eq!(timers_started(&secrets), 0);

        hold(&secrets, 4);
        hold(&secrets, 5);
        tokio::task::yield_now().await;
        assert!(timer_runs(&secrets));
        assert_eq!(timers_started(&secrets), 1, "one timer for both");

        assert!(secrets.take_back(&conversation, 4).is_some());
        tokio::time::sleep(TIME_UP_STEP + Duration::from_secs(1)).await;
        assert!(timer_runs(&secrets), "a value is still held");

        assert!(matches!(
            secrets.claim(&its_run(), &AgentRef::new("bot").unwrap(), &[]),
            Ok(Claim::Release(_))
        ));
        tokio::time::sleep(TIME_UP_STEP + Duration::from_secs(1)).await;
        assert!(!timer_runs(&secrets), "the last value went");

        hold(&secrets, 6);
        assert_eq!(timers_started(&secrets), 2, "a new value starts it again");
    }

    /// What drops a value zeroes it first.
    #[test]
    fn a_value_is_zeroed_when_it_goes() {
        let mut secret = Secret::new("tok-3141-marker");
        assert_eq!(secret.text(), "tok-3141-marker");
        secret.wipe();
        assert!(secret.0.iter().all(|byte| *byte == 0));
        assert_eq!(secret.0.len(), "tok-3141-marker".len());
    }

    /// A secret's message as a phone is sent it, its card in `state` and
    /// with all a card may hold.
    fn on_a_phone(state: &str, more: &Value) -> Value {
        let mut card = json!({
            "response": {"kind": "secret", "label": "npm token", "name": "NPM_TOKEN",
                         "command": "npm publish", "folder": "/w"},
            "state": state, "settledBy": 6, "settledAtMs": 7, "otherwise": "I go on.",
            "byMs": 8, "permission": true, "project": "/w/.git",
        });
        for (field, value) in more.as_object().unwrap() {
            card[field] = value.clone();
            card["response"][field] = value.clone();
        }
        let mut page = json!({"items": [{"seq": 4, "body": "Asks for a password", "ask": card}]});
        without_secret_cards(&mut page);
        page["items"][0].clone()
    }

    #[test]
    fn a_phone_reads_of_a_secrets_card_that_it_is_one_and_its_state() {
        for state in ["open", "answered", "withdrawn", "passed"] {
            assert_eq!(
                on_a_phone(state, &json!({})),
                json!({"seq": 4, "body": "Asks for a password",
                       "ask": {"response": {"kind": "secret"}, "state": state}})
            );
        }
    }

    #[test]
    fn a_field_a_secrets_card_gets_later_does_not_reach_a_phone() {
        assert_eq!(
            on_a_phone("open", &json!({"hint": "starts with npm_"}))["ask"],
            json!({"response": {"kind": "secret"}, "state": "open"})
        );
    }

    #[test]
    fn a_secrets_card_in_a_state_this_build_does_not_know_goes_to_no_phone() {
        assert_eq!(
            on_a_phone("reopened", &json!({})),
            json!({"seq": 4, "body": "Asks for a password"})
        );
    }

    #[test]
    fn a_phone_reads_any_other_question_whole() {
        let page = json!({"items": [{"seq": 5, "body": "Which?",
            "ask": {"response": {"kind": "select", "options": []}, "state": "open"}}]});
        let mut sent = page.clone();
        without_secret_cards(&mut sent);
        assert_eq!(sent, page);
    }
}
