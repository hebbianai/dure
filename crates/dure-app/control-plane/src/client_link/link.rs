//! The links this computer keeps to the remote backends it consented to
//! (#1799, slice 3b). One link for each backend, under one of the consents
//! that hold for it (#2498), while this backend is the mutation authority. A
//! link belongs to the one consent it connected under: it reaches the backend that consent names, over its
//! profile's SSH, and waits on that backend's outbox
//! (`client_outbox.read`), checking before every read that this same
//! consent still holds. A replaced or withdrawn consent stops its link at
//! once, the read in flight with it.
//!
//! Each entry read is decided ([`super::deliver`]): delivered into one of
//! this computer's agents' inboxes, or not, and reported to the remote
//! (`client_outbox.settle`); or held, to try again, while a budget is spent
//! or its recipient can't take it now. A link reads from where its last
//! read ended, across reconnects, so an entry is fetched once; it reads no
//! more while it holds enough, and an idle link only waits on the remote:
//! no timer wakes it unless something is held. A link that can't go on
//! parks until a consent change or the slow sweep. A refused SSH login
//! waits longer each time, unless the profile or login material changes.
//! Where another profile of its backend has consent too, that one's link
//! takes over meanwhile.
//!
//! The remote is not trusted: its answer is bounded in size and its page in
//! entries; every entry it hands out spends its profile's budget, whatever
//! becomes of it; an answer that comes back early and empty slows the link
//! down; what the remote refuses is a refusal, never this computer's own
//! verdict; and nothing it says is logged. A link's state names this
//! computer's own codes only.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;
use std::time::Duration;

use dure_app::{
    AgentIdV1, CLIENT_LINK_DELIVERY_KEPT_MS_V1, CLIENT_OUTBOX_CAPABILITY_V1,
    CLIENT_OUTBOX_CHILD_QUIET_FEATURE_V1, CLIENT_OUTBOX_CHILD_RESULT_KIND_V1,
    CLIENT_OUTBOX_ENTRY_TTL_MS_V1, CLIENT_OUTBOX_MAX_PAGE_BYTES_V1,
    CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1, CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1,
    CLIENT_OUTBOX_MAX_SETTLEMENTS_V1, CLIENT_OUTBOX_MAX_WAIT_MS_V1, CLIENT_OUTBOX_MESSAGE_KIND_V1,
    CLIENT_OUTBOX_RECIPIENT_WORDS_FEATURE_V1, CLIENT_OUTBOX_RELAY_FEATURE_V1,
    CLIENT_OUTBOX_SCHEMA_VERSION_V1, ClientLinkConsentV1, ClientLinkDestinationV1,
    ClientLinkScopeV1, ClientOutboxClientV1, ClientOutboxContentV1, ClientOutboxEntryV1,
    ClientOutboxOutcomeV1, ClientOutboxPageV1, ClientOutboxReadRequestV1, ClientOutboxRecipientV1,
    ClientOutboxSettleRequestV1, ClientOutboxSettleResultV1, ClientOutboxSettlementV1,
};
use dure_backend_client::{
    BACKEND_ERROR_KIND, BACKEND_PROTOCOL_API, DureBackendTransportError, PersistentConnection,
    RuntimeConfig, SelectedProfile, SshLoginInputs, WireResponse, effective_connect_timeout_ms,
    parse_response, request_id, require_ssh_login_at, required_capabilities, selected_profile,
    serialize_request, validate_wire_backend,
};
use futures_util::FutureExt as _;
use serde::Serialize;
use tokio::sync::{Notify, RwLock};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::budget::{Budgets, Rates, RelayRecipients};
use super::deliver::{Decision, Held, Lane, RECHECK, decide, refuse};
use super::reach::{Reached, profile_in};
use crate::ServiceState;
use crate::capability_wire::{clock, random_id};

/// How long the parts of a link wait.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LinkTiming {
    /// How long a read waits on the remote for a first entry.
    pub(crate) read_wait: Duration,
    /// The wait after a failure, doubled with each failure in a row, up to
    /// `longest_retry`.
    pub(crate) first_retry: Duration,
    pub(crate) longest_retry: Duration,
    /// The slow sweep that catches what no signal names, such as a profile
    /// catalog another program edited, and gives parked links one try.
    pub(crate) sweep: Duration,
    /// The fewest time between two reads. An empty answer that comes back
    /// before half the read's wait doubles it, up to the read's wait.
    pub(crate) least_between_reads: Duration,
    /// How long a connection must hold for its failures and backoff to
    /// start over, unless a read waited out half its wait first.
    pub(crate) held_long_enough: Duration,
    /// How long a relay is held while the backend it is for can't take it,
    /// before it settles not delivered rather than waiting out the remote's
    /// week. Waiting for a budget alone doesn't count.
    pub(crate) relay_held_at_most: Duration,
}

impl LinkTiming {
    pub(crate) const STANDARD: Self = Self {
        read_wait: Duration::from_millis(CLIENT_OUTBOX_MAX_WAIT_MS_V1),
        first_retry: Duration::from_secs(1),
        longest_retry: Duration::from_secs(30),
        sweep: Duration::from_secs(300),
        least_between_reads: Duration::from_secs(1),
        held_long_enough: Duration::from_secs(30),
        relay_held_at_most: Duration::from_secs(60 * 60),
    };
}

/// Failures in a row after which a link that keeps failing parks.
const PARK_AFTER_FAILURES: u32 = 8;

/// Entries a link holds at which it reads no more until some are decided:
/// all that a remote's outbox keeps waiting for one computer. Whatever waits
/// there fits, so one agent's queue never keeps the link from reading
/// another's messages, and nothing is refused to make room.
pub(crate) const MAX_HELD: usize = CLIENT_OUTBOX_MAX_QUEUED_PER_CLIENT_V1 as usize;

/// The most an answer to one read may weigh: a full page and its envelope.
const MAX_ANSWER_BYTES: usize = CLIENT_OUTBOX_MAX_PAGE_BYTES_V1 + 64 * 1024;

/// Why a link isn't reading: this computer's own words for it, never the
/// remote's.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkFailure {
    /// The backend's profile doesn't name `client_outbox.v1`: the backend
    /// can't keep messages for this computer.
    Unsupported,
    /// The backend answered the read with a refusal of its own, whatever it
    /// said.
    Refused,
    /// The server was reached, and its SSH accepted none of our keys. An app
    /// that takes no other word for it reads this one; see [`said`].
    #[serde(rename = "unreachable")]
    LoginDenied,
    /// It couldn't be reached, or the connection broke.
    Unreachable,
    /// It answered with something this computer won't read: malformed, too
    /// large, too many entries, or a cursor that goes back.
    Malformed,
    /// The answer didn't match the backend the profile expects, or its
    /// clock: it may have been replaced since the profile was added.
    Stale,
    /// Its profile points elsewhere, or pins another host key, than the
    /// consent was given for.
    Moved,
    /// This computer couldn't keep or make what the link needs.
    Local,
}

impl LinkFailure {
    /// Whether retrying can't help until something changes: the link parks
    /// at once.
    pub(crate) fn parks(self) -> bool {
        matches!(
            self,
            Self::Unsupported | Self::Malformed | Self::Moved | Self::Local | Self::LoginDenied
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LinkPhase {
    Linking,
    Reading,
    Retrying,
    /// It stopped trying until the keeper next wakes.
    Parked,
}

/// What a link holds for one agent.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaitingFor {
    /// The agent's ID, once this computer found it or when the sender named
    /// it by one; otherwise `name` is what the sender named it by.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) agent_id: Option<AgentIdV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    /// The profile of the backend the agent is on, for relays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) on: Option<String>,
    pub(crate) count: u32,
    /// When the oldest was sent, as its backend says, within the week a
    /// backend keeps one.
    pub(crate) oldest_sent_at_ms: i64,
}

/// Whom `held` waits for, the one that waits longest first.
fn waiting_for(held: &VecDeque<Held>) -> Vec<WaitingFor> {
    let mut agents: HashMap<(Option<String>, String), WaitingFor> = HashMap::new();
    for held in held {
        let Some(entry) = held.entry.as_deref() else {
            continue;
        };
        let (agent_id, name) = match (&held.recipient, &entry.recipient) {
            (Some(agent_id), _) | (None, ClientOutboxRecipientV1::AgentId(agent_id)) => {
                (Some(agent_id.clone()), None)
            }
            (None, ClientOutboxRecipientV1::Relay(relay)) => (Some(relay.agent_id.clone()), None),
            (None, ClientOutboxRecipientV1::Name(name)) => (None, Some(name.clone())),
        };
        let sent_at_ms = entry
            .created_at_ms
            .max(
                held.read_at_ms
                    .saturating_sub(CLIENT_OUTBOX_ENTRY_TTL_MS_V1),
            )
            .min(held.read_at_ms);
        let on = held.relayed_to().map(str::to_owned);
        let key = agent_id.as_ref().map_or_else(
            || format!("name:{}", name.as_deref().unwrap_or_default()),
            |agent_id| format!("agent:{}", agent_id.as_str()),
        );
        let agent = agents
            .entry((on.clone(), key))
            .or_insert_with(|| WaitingFor {
                agent_id,
                name,
                on,
                count: 0,
                oldest_sent_at_ms: sent_at_ms,
            });
        agent.count = agent.count.saturating_add(1);
        agent.oldest_sent_at_ms = agent.oldest_sent_at_ms.min(sent_at_ms);
    }
    let mut waiting: Vec<WaitingFor> = agents.into_values().collect();
    waiting.sort_by(|a, b| {
        (a.oldest_sent_at_ms, &a.on, &a.agent_id, &a.name).cmp(&(
            b.oldest_sent_at_ms,
            &b.on,
            &b.agent_id,
            &b.name,
        ))
    });
    waiting
}

/// What one profile's link is doing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LinkState {
    pub(crate) phase: LinkPhase,
    pub(crate) last_read_at_ms: Option<i64>,
    /// Messages from that backend delivered to this computer's agents since
    /// the link began.
    pub(crate) delivered: u64,
    /// Entries read since the link began that never will be: no agent here
    /// by that name or ID that the consent opens up, or one that can never
    /// receive again.
    pub(crate) not_delivered: u64,
    /// Entries held now: they wait for a budget, or for their recipient.
    pub(crate) held: u32,
    /// Whom those wait for, the one that waits longest first. Said on this
    /// computer only, never to the backend that sent them.
    pub(crate) waiting: Vec<WaitingFor>,
    pub(crate) failures_in_a_row: u32,
    #[serde(flatten, serialize_with = "said")]
    pub(crate) last_failure: Option<LinkFailure>,
}

/// Released apps refuse the whole answer over a failure they don't know, so
/// a refused login goes out as `unreachable` with `loginDenied` beside it.
fn said<S: serde::Serializer>(failure: &Option<LinkFailure>, to: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Said {
        last_failure: Option<LinkFailure>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        login_denied: bool,
    }
    Said {
        last_failure: *failure,
        login_denied: *failure == Some(LinkFailure::LoginDenied),
    }
    .serialize(to)
}

/// A relay and an outbox make separate SSH connections with the same login.
/// Keep the refusal beside the profile's failure count, off the wire.
struct ProfileState {
    link: LinkState,
    denied: Option<LoginPause>,
}

struct LoginPause {
    inputs: Option<Box<SshLoginInputs>>,
    /// Refusals only: an outage before one must not lengthen its wait.
    refusals: u32,
    until: Instant,
}

impl ProfileState {
    fn reset_failures(&mut self) {
        self.denied = None;
        self.link.failures_in_a_row = 0;
        self.link.last_failure = None;
    }
}

impl Default for ProfileState {
    fn default() -> Self {
        Self {
            link: LinkState {
                phase: LinkPhase::Parked,
                last_read_at_ms: None,
                delivered: 0,
                not_delivered: 0,
                held: 0,
                waiting: Vec::new(),
                failures_in_a_row: 0,
                last_failure: None,
            },
            denied: None,
        }
    }
}

/// Where a profile's link has read to in the remote outbox: its epoch and
/// the sequence after the last entry read.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Cursor {
    epoch: String,
    after: u64,
}

/// What a profile's link keeps across reconnects under one consent: where
/// it has read to, what it holds, and what it decided and hasn't reported
/// yet. A link takes it while it runs.
#[derive(Debug)]
struct Slot {
    consent_id: String,
    cursor: Option<Cursor>,
    held: VecDeque<Held>,
    /// Since when another backend hasn't taken what is held for one of its
    /// agents, by lane: from the first it couldn't take until it takes one.
    /// This clock stops while the computer sleeps.
    untaken_since: HashMap<Lane, Instant>,
    to_settle: Vec<ClientOutboxSettlementV1>,
}

/// The links: what each is doing, what each keeps, and what wakes their
/// keeper.
pub(crate) struct Links {
    timing: LinkTiming,
    rates: Rates,
    /// Consents changed, or a link stopped: look again now.
    changed: Notify,
    states: Mutex<BTreeMap<String, ProfileState>>,
    slots: Mutex<HashMap<String, Slot>>,
    /// Each profile's budgets, whatever its consent and however its links
    /// end: kept for as long as this backend runs.
    budgets: Mutex<HashMap<String, Arc<Mutex<Budgets>>>>,
    /// Each profile's gate: the generation of its consent. Delivering holds
    /// it to read from the check to the delivery's end; a consent change
    /// takes it to write, so it waits for a delivery in flight and none
    /// begins after it under the consent before.
    gates: Mutex<HashMap<String, Arc<RwLock<u64>>>>,
    /// The budgets of the agents relays go to, shared by every profile.
    relay_recipients: Mutex<RelayRecipients>,
    /// The entries being decided, by digest.
    deciding: Mutex<HashSet<String>>,
    /// A client was answered while the consents couldn't be read.
    answered_unread: AtomicBool,
}

/// An entry taken by [`Links::decide_alone`], until this is dropped.
pub(crate) struct Deciding<'a> {
    links: &'a Links,
    digest: String,
}

impl Drop for Deciding<'_> {
    fn drop(&mut self) {
        self.links.entries_being_decided().remove(&self.digest);
    }
}

/// A profile's consent generation, held while one message is delivered.
pub(crate) type Gate = Arc<RwLock<u64>>;

/// The relay from `from` to `to` as the gates name it: never a profile ID,
/// which has no `>`.
pub(crate) fn relay_gate_key(from: &str, to: &str) -> String {
    format!("{from}>{to}")
}

impl Links {
    pub(crate) fn new(timing: LinkTiming, rates: Rates) -> Self {
        Self {
            timing,
            rates,
            changed: Notify::new(),
            states: Mutex::new(BTreeMap::new()),
            slots: Mutex::new(HashMap::new()),
            budgets: Mutex::new(HashMap::new()),
            gates: Mutex::new(HashMap::new()),
            relay_recipients: Mutex::new(RelayRecipients::new(rates)),
            deciding: Mutex::new(HashSet::new()),
            answered_unread: AtomicBool::new(false),
        }
    }

    fn entries_being_decided(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.deciding.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes the entry `digest` names to decide what becomes of it; `None`
    /// while another link has it.
    pub(crate) fn decide_alone(&self, digest: &str) -> Option<Deciding<'_>> {
        self.entries_being_decided()
            .insert(digest.to_owned())
            .then(|| Deciding {
                links: self,
                digest: digest.to_owned(),
            })
    }

    /// The gate of the relay from `from` to `to`: its consent's generation.
    pub(crate) fn relay_gate(&self, from: &str, to: &str) -> Gate {
        self.gate(&relay_gate_key(from, to))
    }

    /// The budgets of the agents relays go to.
    pub(crate) fn relay_recipients(&self) -> std::sync::MutexGuard<'_, RelayRecipients> {
        self.relay_recipients
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// `profile_id`'s gate.
    pub(crate) fn gate(&self, profile_id: &str) -> Gate {
        Arc::clone(
            self.gates
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(profile_id.to_owned())
                .or_default(),
        )
    }

    /// A consent of these profiles is changing: once this returns, no
    /// message is being delivered under the consent before, and none will
    /// be. All profiles when `profiles` is `None`.
    pub(crate) async fn close_gates(&self, profiles: Option<&[&str]>) {
        let gates: Vec<Gate> = match profiles {
            Some(profiles) => profiles.iter().map(|profile| self.gate(profile)).collect(),
            None => self
                .gates
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .values()
                .cloned()
                .collect(),
        };
        for gate in gates {
            *gate.write().await += 1;
        }
    }

    /// Closes the gates named `keys`, in their sorted order, and keeps them
    /// closed while `change` runs: nothing is delivered or relayed under
    /// them meanwhile, and once it returns, nothing is under what it
    /// changed. Every holder of more than one gate takes them in this order.
    pub(crate) async fn close_gates_while<T>(
        &self,
        keys: &[&str],
        change: impl std::future::Future<Output = T>,
    ) -> T {
        let mut keys = keys.to_vec();
        keys.sort_unstable();
        keys.dedup();
        let mut closed = Vec::with_capacity(keys.len());
        for key in keys {
            let mut guard = self.gate(key).write_owned().await;
            *guard += 1;
            closed.push(guard);
        }
        let changed = change.await;
        drop(closed);
        changed
    }

    /// `profile_id`'s budgets.
    pub(crate) fn budgets(&self, profile_id: &str) -> Arc<Mutex<Budgets>> {
        let rates = self.rates;
        Arc::clone(
            self.budgets
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(profile_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(Budgets::new(rates, Instant::now())))),
        )
    }

    /// Has the keeper tell clients to ask again once the consents can be read:
    /// one was answered while they couldn't.
    pub(crate) fn answered_unread(&self) {
        self.answered_unread.store(true, Ordering::Release);
    }

    /// Wakes the keeper: the consents changed.
    pub(crate) fn consents_changed(&self) {
        self.changed.notify_one();
    }

    pub(crate) fn state(&self, profile_id: &str) -> Option<LinkState> {
        self.states()
            .get(profile_id)
            .map(|profile| profile.link.clone())
    }

    fn states(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, ProfileState>> {
        self.states.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// An agent can unlock, or the server accept a key, with no observable
    /// local change. Retry after one sweep, then two, at most an hour apart.
    pub(super) fn login_denied(&self, home: &Path, id: &str) {
        let inputs = login_inputs(home, id);
        let mut states = self.states();
        let profile = states.entry(id.to_owned()).or_default();
        let now = Instant::now();
        if profile
            .denied
            .as_ref()
            .is_some_and(|pause| pause.until > now)
        {
            return; // Another connection in flight already counted it.
        }
        let refusals = profile.denied.as_ref().map_or(0, |pause| pause.refusals);
        let link = &mut profile.link;
        link.last_failure = Some(LinkFailure::LoginDenied);
        let wait = self
            .timing
            .sweep
            .saturating_mul(2_u32.saturating_pow(refusals))
            .min(Duration::from_secs(60 * 60));
        link.failures_in_a_row = link.failures_in_a_row.saturating_add(1);
        profile.denied = Some(LoginPause {
            inputs,
            refusals: refusals.saturating_add(1),
            until: now + wait,
        });
    }

    /// Both the keeper and a relay check this before dialing the profile.
    pub(super) fn login_wait(&self, home: &Path, id: &str) -> Option<Instant> {
        // Never hold the state lock over filesystem access.
        self.states().get(id)?.denied.as_ref()?;
        let inputs = login_inputs(home, id);
        let mut states = self.states();
        let profile = states.get_mut(id)?;
        let pause = profile.denied.as_ref()?;
        if pause.inputs != inputs {
            profile.reset_failures();
            return None;
        }
        (pause.until > Instant::now()).then_some(pause.until)
    }

    /// Only a new login proves recovery. A pre-existing connection may
    /// keep reading after a relay was refused.
    pub(super) fn signed_in(&self, id: &str, started: Instant) {
        if let Some(profile) = self.states().get_mut(id)
            && profile
                .denied
                .as_ref()
                .is_some_and(|pause| pause.until <= started)
        {
            profile.reset_failures();
        }
    }

    /// A link begins, or begins again. Only the keeper begins one. `fresh`
    /// after a consent change; otherwise, after a sweep, the failures in a
    /// row are kept, so a link that parked after failing gets one try.
    fn begin(&self, profile_id: &str, fresh: bool) {
        let mut states = self.states();
        let profile = states.entry(profile_id.to_owned()).or_default();
        profile.link.phase = LinkPhase::Linking;
        if fresh && profile.denied.is_none() {
            profile.reset_failures();
        }
    }

    /// Changes a live link's state; a forgotten one stays forgotten.
    fn update(&self, profile_id: &str, change: impl FnOnce(&mut LinkState)) {
        if let Some(profile) = self.states().get_mut(profile_id) {
            change(&mut profile.link);
        }
    }

    /// Forgets what the links of every profile but those `stays` names were
    /// doing and kept.
    fn forget_but(&self, holding: &HashSet<LinkKey>, stays: impl Fn(&str) -> bool) {
        // A relay can still dial a profile whose outbox another link reads.
        self.states().retain(|id, profile| {
            stays(id) || (profile.denied.is_some() && holding.iter().any(|(held, _)| held == id))
        });
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|profile_id, _| stays(profile_id));
    }

    /// What a link under `consent_id` starts from: what the profile's last
    /// link under the same consent kept, or nothing. Under another consent,
    /// entries are read again from the start; what was decided stays
    /// decided, as the store keeps it.
    fn take_slot(&self, profile_id: &str, consent_id: &str) -> Slot {
        let kept = self
            .slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(profile_id);
        match kept {
            Some(slot) if slot.consent_id == consent_id => slot,
            _ => Slot {
                consent_id: consent_id.to_owned(),
                cursor: None,
                held: VecDeque::new(),
                untaken_since: HashMap::new(),
                to_settle: Vec::new(),
            },
        }
    }

    fn put_slot(&self, profile_id: &str, slot: Slot) {
        self.slots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(profile_id.to_owned(), slot);
    }

    /// Counts a failure; whether the link should park.
    fn failed(&self, profile_id: &str, failure: LinkFailure) -> bool {
        let mut parks = failure.parks();
        self.update(profile_id, |state| {
            state.failures_in_a_row = state.failures_in_a_row.saturating_add(1);
            state.last_failure = Some(failure);
            parks |= state.failures_in_a_row >= PARK_AFTER_FAILURES;
            state.phase = if parks {
                LinkPhase::Parked
            } else {
                LinkPhase::Retrying
            };
        });
        parks
    }
}

pub(crate) type Boxed<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The remote backends' outboxes, behind a seam: tests use a fake remote.
pub(crate) trait RemoteOutboxes: Send + Sync {
    /// Opens a connection to the backend `consent` names, only while its
    /// profile points there and pins what the consent pinned.
    fn open<'a>(
        &'a self,
        home: &'a Path,
        consent: &'a ClientLinkConsentV1,
    ) -> Boxed<'a, Result<Box<dyn RemoteOutbox>, LinkFailure>>;
}

/// One connection to a remote backend's outbox.
pub(crate) trait RemoteOutbox: Send {
    fn read<'a>(
        &'a mut self,
        request: &'a ClientOutboxReadRequestV1,
    ) -> Boxed<'a, Result<ClientOutboxPageV1, LinkFailure>>;

    /// Reports what became of entries read. The remote keeps the first
    /// report of each; what it says back changes nothing here.
    fn settle<'a>(
        &'a mut self,
        request: &'a ClientOutboxSettleRequestV1,
    ) -> Boxed<'a, Result<(), LinkFailure>>;
}

/// How a link ended.
enum LinkEnd {
    /// Its consent stopped holding, or this backend stopped being the
    /// authority.
    Stopped,
    Parked,
    /// Its profile keeps the retry time, shared with relays.
    LoginDenied,
}

type Parked = HashSet<LinkKey>;

fn login_inputs(home: &Path, id: &str) -> Option<Box<SshLoginInputs>> {
    SshLoginInputs::read(
        home,
        id,
        crate::owner_write_access::account::home().as_deref(),
    )
    .map(Box::new)
}

/// A running link, aborted when dropped: links never outlive their keeper.
struct Running(JoinHandle<LinkEnd>);

impl Running {
    /// Stops it and waits until it has: nothing it was doing goes on after.
    async fn stop(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What names a link: its profile and its consent. A replaced consent is a
/// new link.
type LinkKey = (String, String);

fn key_of(consent: &ClientLinkConsentV1) -> LinkKey {
    (consent.profile_id.clone(), consent.consent_id.clone())
}

/// The consents links run under: one for each backend, so that what its
/// outbox holds is read once, whichever of its profiles have consent. A link
/// only stands in for a profile that its server proved itself to
/// ([`Reached::serves`]), so the one that pins fewer keys goes first: it
/// stands in for the other, and not the other way round. Of two that pin the
/// same, the one that runs stays, else the wider scope goes first, then the
/// older consent. One whose link parked is passed over, so another of its
/// backend takes over, under its own scope; that one reads on until a link
/// that stands in for it reads again.
fn one_for_each_backend(
    home: &Path,
    links: &Links,
    holding: &[ClientLinkConsentV1],
    running: &HashMap<LinkKey, Running>,
    parked: &Parked,
) -> BTreeMap<LinkKey, ClientLinkConsentV1> {
    let runs = |consent: &ClientLinkConsentV1| running.contains_key(&key_of(consent));
    let reads = |consent: &ClientLinkConsentV1| {
        runs(consent)
            && links
                .state(&consent.profile_id)
                .is_some_and(|link| link.phase == LinkPhase::Reading)
    };
    let mut candidates: Vec<(&ClientLinkConsentV1, Option<Reached>)> = holding
        .iter()
        .filter(|consent| !parked.contains(&key_of(consent)))
        .map(|consent| (consent, profile_in(home, &consent.profile_id).ok()))
        .collect();
    candidates.sort_by_key(|(consent, reached)| {
        (
            reached.as_ref().map(Reached::pins),
            !runs(consent),
            consent.scope != ClientLinkScopeV1::Any,
            consent.granted_at_ms,
        )
    });
    let mut chosen: Vec<(&ClientLinkConsentV1, Option<Reached>)> = Vec::new();
    for (consent, reached) in candidates {
        let served = chosen.iter().any(|(other, link)| {
            link.as_ref()
                .zip(reached.as_ref())
                .is_some_and(|(link, reached)| {
                    link.serves(reached) && (reached.serves(link) || reads(other) || !runs(consent))
                })
        });
        if !served {
            chosen.push((consent, reached));
        }
    }
    chosen
        .into_iter()
        .map(|(consent, _)| (key_of(consent), consent.clone()))
        .collect()
}

/// The first of `running` to end, and how. One that panicked parks.
async fn first_ended(running: &mut HashMap<LinkKey, Running>) -> (LinkKey, LinkEnd) {
    std::future::poll_fn(|context| {
        for (key, link) in running.iter_mut() {
            if let Poll::Ready(end) = link.0.poll_unpin(context) {
                return Poll::Ready((key.clone(), end.unwrap_or(LinkEnd::Parked)));
            }
        }
        Poll::Pending
    })
    .await
}

/// Reconcile links on consent changes, link exits and the slow sweep.
/// Stop revoked links and withdraw queued turns. Leave everything alone
/// when the consents cannot be read.
pub(crate) async fn keep(state: Arc<ServiceState>) {
    // A backend staged to replace another serves before it is the
    // authority; it links as soon as it is.
    state.wait_for_mutation_authority().await;
    super::forget_missing_profiles(&state).await;
    let links = Arc::clone(&state.client_links);
    let mut running: HashMap<LinkKey, Running> = HashMap::new();
    let mut parked = Parked::new();
    let mut fresh = true;
    let mut sweep_at = Instant::now() + links.timing.sweep;
    let mut held = None;
    loop {
        let changed = links.changed.notified();
        tokio::pin!(changed);
        if changed.as_mut().enable() {
            parked.clear();
            fresh = true;
        }
        let (reconciled, login_at) =
            look(&state, &mut running, &mut parked, fresh, &mut held).await;
        let look_again_at = if reconciled {
            sweep_at
        } else {
            sweep_at.min(Instant::now() + RECONCILE_AGAIN)
        };
        // A login deadline must neither restart unrelated parked links
        // nor be pushed back by a change to another consent.
        let wake = login_at.map_or(look_again_at, |at| at.min(look_again_at));
        let restart = tokio::select! {
            biased;
            (key, end) = first_ended(&mut running) => {
                running.remove(&key);
                match end {
                    LinkEnd::Parked => {
                        parked.insert(key);
                        None
                    }
                    LinkEnd::LoginDenied => None,
                    // Its consent changed: there may be a link to begin.
                    LinkEnd::Stopped => Some(true),
                }
            }
            () = &mut changed => Some(true),
            () = tokio::time::sleep_until(wake) => (wake == look_again_at).then_some(false),
        };
        if let Some(after_a_change) = restart {
            parked.clear();
            fresh = after_a_change;
            sweep_at = Instant::now() + links.timing.sweep;
        }
    }
}

/// One look of [`keep`]: stops the links that shouldn't run and begins those
/// that should. Returns whether withdrawals finished and when the first
/// refused login can be tried again.
async fn look(
    state: &Arc<ServiceState>,
    running: &mut HashMap<LinkKey, Running>,
    parked: &mut Parked,
    fresh: bool,
    held: &mut Option<HashSet<LinkKey>>,
) -> (bool, Option<Instant>) {
    let links = &state.client_links;
    let authority = state.is_mutation_authority();
    let holding = if authority {
        // A profile removed and added again shares nothing with its backend's
        // others until what it left is settled.
        let _ = super::consents(state).await;
        super::try_holding_consents(state).await
    } else {
        Ok(Vec::new())
    };
    let Ok(holding) = holding else {
        return (true, None);
    };
    // Whether a child on a server is reported to its parent here goes with
    // its consent, which names no child.
    let profiles: HashSet<_> = holding.iter().map(key_of).collect();
    let unread_before = links.answered_unread.swap(false, Ordering::AcqRel);
    if unread_before || held.as_ref().is_some_and(|before| *before != profiles) {
        state.agent_manager_changes.announce_any();
    }
    if let Some(before) = held.as_ref() {
        for (id, _) in before.difference(&profiles) {
            if let Some(profile) = links.states().get_mut(id) {
                profile.reset_failures();
            }
        }
    }
    parked.retain(|key| profiles.contains(key));
    let mut blocked = parked.clone();
    let login_at = profiles
        .iter()
        .filter(|key| !running.contains_key(*key))
        .filter_map(|key| {
            let until = links.login_wait(&state.home, &key.0)?;
            blocked.insert(key.clone());
            Some(until)
        })
        .min();
    let wanted = one_for_each_backend(&state.home, links, &holding, running, &blocked);
    // What became of entries is kept only while a remote may hand them
    // out again.
    if let Ok(now_ms) = clock() {
        let _ = state
            .store
            .forget_client_link_deliveries(now_ms.saturating_sub(CLIENT_LINK_DELIVERY_KEPT_MS_V1))
            .await;
    }
    for key in running.keys().cloned().collect::<Vec<_>>() {
        if !wanted.contains_key(&key)
            && let Some(link) = running.remove(&key)
        {
            link.stop().await;
        }
    }
    // What a profile without a holding consent still has waiting to
    // start a turn is taken back, now that no link of it can queue more:
    // on every look, the first after a start too, and again soon after a
    // look that couldn't. A backend that isn't the authority changes
    // nothing.
    let reconciled = !authority || {
        let profiles: Vec<&str> = holding
            .iter()
            .map(|consent| consent.profile_id.as_str())
            .collect();
        super::withdraw_queued_inputs(state, &profiles).await
    };
    // What a link is doing stays to be read while it runs, or while it is
    // parked under a consent that holds.
    links.forget_but(&profiles, |profile_id| {
        let names = |key: &LinkKey| key.0 == profile_id;
        wanted.keys().any(names) || blocked.iter().any(names)
    });
    *held = Some(profiles);
    for (key, consent) in wanted {
        if running.contains_key(&key) {
            continue;
        }
        links.begin(&key.0, fresh);
        running.insert(key, Running(tokio::spawn(link(Arc::clone(state), consent))));
    }
    (reconciled, login_at)
}

/// How soon the keeper looks again after it couldn't take back what a
/// stopped consent left waiting.
const RECONCILE_AGAIN: Duration = Duration::from_secs(5);

/// Whether `consent`, this same consent, holds now and this backend may act
/// on it: under the key, for where its profile points and what it pins.
async fn still_holds(state: &ServiceState, consent: &ClientLinkConsentV1) -> bool {
    state.is_mutation_authority()
        && super::holding_consents(state)
            .await
            .iter()
            .any(|held| held.consent_id == consent.consent_id)
}

/// One link, under one consent: connects, reads from where the last read
/// ended, and starts over after a failure, waiting longer each time, until
/// it parks or its consent stops holding.
async fn link(state: Arc<ServiceState>, consent: ClientLinkConsentV1) -> LinkEnd {
    let links = Arc::clone(&state.client_links);
    let profile_id = consent.profile_id.as_str();
    let timing = links.timing;
    let client = match this_client(&state).await {
        Ok(client) => client,
        Err(failure) => {
            links.failed(profile_id, failure);
            return LinkEnd::Parked;
        }
    };
    let mut retry = timing.first_retry;
    let mut slot = links.take_slot(profile_id, &consent.consent_id);
    // The consent's generation as this link begins: a change after it stops
    // the link, and the keeper begins it again.
    let gate = links.gate(profile_id);
    let generation = *gate.read().await;
    let end = loop {
        if !still_holds(&state, &consent).await {
            break LinkEnd::Stopped;
        }
        if links.login_wait(&state.home, profile_id).is_some() {
            links.update(profile_id, |link| link.phase = LinkPhase::Parked);
            break LinkEnd::LoginDenied;
        }
        links.update(profile_id, |link| link.phase = LinkPhase::Linking);
        let failure = match state.remote_outboxes.open(&state.home, &consent).await {
            Ok(remote) => match serve(
                &state,
                &consent,
                (&gate, generation),
                &client,
                &mut slot,
                remote,
            )
            .await
            {
                Ok(()) => break LinkEnd::Stopped,
                Err((failure, proved)) => {
                    if proved {
                        retry = timing.first_retry;
                    }
                    failure
                }
            },
            Err(failure) => failure,
        };
        let denied = failure == LinkFailure::LoginDenied;
        if denied {
            links.login_denied(&state.home, profile_id);
        }
        if denied || links.login_wait(&state.home, profile_id).is_some() {
            links.update(profile_id, |link| link.phase = LinkPhase::Parked);
            break LinkEnd::LoginDenied;
        }
        if links.failed(profile_id, failure) {
            break LinkEnd::Parked;
        }
        tokio::time::sleep(retry).await;
        retry = (retry * 2).min(timing.longest_retry);
    };
    links.put_slot(profile_id, slot);
    end
}

/// Serves the link on one connection until a read or a report fails, or
/// the consent stops holding (`Ok`): decides what is held, reports what was
/// decided, and reads more while it holds few enough. A failure says
/// whether the connection proved itself first: it held long enough, or a
/// read waited out half its wait. Only then do the failures in a row, and
/// the backoff, start over.
async fn serve(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    generation: (&Gate, u64),
    client: &ClientOutboxClientV1,
    slot: &mut Slot,
    mut remote: Box<dyn RemoteOutbox>,
) -> Result<(), (LinkFailure, bool)> {
    let links = &state.client_links;
    let profile_id = consent.profile_id.as_str();
    let timing = links.timing;
    let budgets = links.budgets(profile_id);
    let connected = Instant::now();
    let mut proved = false;
    let mut pace = timing.least_between_reads;
    loop {
        if !still_holds(state, consent).await {
            return Ok(());
        }
        let (next, changed) = drain(
            state,
            consent,
            generation,
            slot,
            &budgets,
            timing.relay_held_at_most,
        )
        .await;
        // What was decided is reported before anything else; what a report
        // that failed carried is reported on the next connection.
        while !slot.to_settle.is_empty() {
            let count = slot.to_settle.len().min(CLIENT_OUTBOX_MAX_SETTLEMENTS_V1);
            let request = ClientOutboxSettleRequestV1 {
                schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
                client_id: client.client_id.clone(),
                settlements: slot.to_settle[..count].to_vec(),
            };
            remote
                .settle(&request)
                .await
                .map_err(|failure| (failure, proved))?;
            slot.to_settle.drain(..count);
        }
        if changed {
            // The consent changed: the keeper begins the link again.
            return Ok(());
        }
        let now = Instant::now();
        // It reads no more while it holds enough, or while the profile's
        // budget is spent: every entry read spends it.
        let budget = budgets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .profile_ready_at(now);
        if slot.held.len() >= MAX_HELD || budget > now {
            // What it waits for: the budget if that is spent, and the first of
            // what is held that may go.
            let until = [(budget > now).then_some(budget), next]
                .into_iter()
                .flatten()
                .min();
            tokio::time::sleep_until(until.unwrap_or(now + RECHECK)).await;
            continue;
        }
        links.update(profile_id, |link| link.phase = LinkPhase::Reading);
        let after = slot.cursor.as_ref().map_or(0, |cursor| cursor.after);
        // While something is held, a read waits only until it may go.
        let wait = next.map_or(timing.read_wait, |at| {
            at.saturating_duration_since(now)
                .clamp(timing.least_between_reads, timing.read_wait)
        });
        let request = ClientOutboxReadRequestV1 {
            schema_version: CLIENT_OUTBOX_SCHEMA_VERSION_V1,
            client: client.clone(),
            after_sequence: after,
            wait_ms: u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
            accepts: vec![
                CLIENT_OUTBOX_MESSAGE_KIND_V1.into(),
                CLIENT_OUTBOX_CHILD_RESULT_KIND_V1.into(),
                CLIENT_OUTBOX_CHILD_QUIET_FEATURE_V1.into(),
                CLIENT_OUTBOX_RELAY_FEATURE_V1.into(),
                CLIENT_OUTBOX_RECIPIENT_WORDS_FEATURE_V1.into(),
            ],
        };
        let started = Instant::now();
        let page = remote
            .read(&request)
            .await
            .and_then(|page| bounded(page, after))
            .map_err(|failure| (failure, proved))?;
        links.signed_in(profile_id, connected);
        let elapsed = started.elapsed();
        // Only a read that waited out half a full read's wait proves the
        // connection; a shorter wait, while something is held, doesn't.
        proved |= elapsed >= timing.read_wait / 2 || connected.elapsed() >= timing.held_long_enough;
        let waited = elapsed >= wait / 2;
        let read = page.entries.len();
        // Every entry a remote hands out spends its profile's budget,
        // whatever becomes of it: expired, held twice, unreadable, or from
        // an outbox that started over.
        {
            let mut budgets = budgets.lock().unwrap_or_else(PoisonError::into_inner);
            for _ in 0..read {
                budgets.spend_profile(now);
            }
        }
        match &slot.cursor {
            // The remote's outbox started over: what was held from it is
            // gone, and it is read from its start.
            Some(cursor) if cursor.epoch != page.epoch => {
                slot.held.clear();
                slot.cursor = Some(Cursor {
                    epoch: page.epoch,
                    after: 0,
                });
            }
            _ => {
                take_in(slot, client, &page.epoch, page.entries);
                slot.cursor = Some(Cursor {
                    epoch: page.epoch,
                    after: page.next_sequence,
                });
            }
        }
        let now_ms = clock().ok();
        let held = u32::try_from(slot.held.len()).unwrap_or(u32::MAX);
        let waiting = waiting_for(&slot.held);
        links.update(profile_id, |link| {
            link.last_read_at_ms = now_ms;
            link.held = held;
            link.waiting = waiting;
            if proved && link.last_failure != Some(LinkFailure::LoginDenied) {
                link.failures_in_a_row = 0;
                link.last_failure = None;
            }
        });
        // An answer with nothing in it that came back before half its wait
        // (another reader of the same client took the remote's hold, or the
        // remote doesn't wait) slows the link down, up to the read's wait.
        pace = if read == 0 && !waited {
            (pace * 2).min(timing.read_wait)
        } else {
            timing.least_between_reads
        };
        tokio::time::sleep_until(started + pace).await;
    }
}

/// Holds the entries of a page, after what is held already, each once. An
/// entry this computer can't read is held to be reported as not delivered
/// when its ID can be; one that names another computer is read as one it
/// can't. An entry with no ID it can report is left: the remote expires it.
fn take_in(
    slot: &mut Slot,
    client: &ClientOutboxClientV1,
    epoch: &str,
    entries: Vec<serde_json::Value>,
) {
    let read_at_ms = clock().unwrap_or(0);
    let mut held: HashSet<String> = slot.held.iter().map(|held| held.entry_id.clone()).collect();
    for value in entries {
        let next = match ClientOutboxEntryV1::read(&value) {
            Ok(entry) if entry.client_id == client.client_id => {
                Held::readable(epoch, entry, read_at_ms)
            }
            _ => match value.get("entryId").and_then(serde_json::Value::as_str) {
                Some(entry_id) if reportable(entry_id) => {
                    Held::unreadable(epoch, entry_id, read_at_ms)
                }
                _ => continue,
            },
        };
        if held.insert(next.entry_id.clone()) {
            slot.held.push_back(next);
        }
    }
}

/// An entry ID as a remote mints one: 32 lowercase hex digits.
fn reportable(entry_id: &str) -> bool {
    entry_id.len() == 32
        && entry_id
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Decides what is held, in order, adding what to report to the slot, and
/// says when what stays held may go next. An entry for a lane that already
/// waits waits behind it, so each recipient's messages keep their order,
/// however many wait. A relay its backend couldn't take for
/// `relay_held_at_most`, and can't when asked again, is reported as not
/// delivered, with those behind it held as long. Of a Run's results from one
/// child to one parent only the latest held is tried: an older one is
/// reported as not delivered. An entry the remote no longer hands out, or
/// held as long as a remote keeps one, is let go.
async fn drain(
    state: &ServiceState,
    consent: &ClientLinkConsentV1,
    generation: (&Gate, u64),
    slot: &mut Slot,
    budgets: &Mutex<Budgets>,
    relay_held_at_most: Duration,
) -> (Option<Instant>, bool) {
    let relay_held_at_most_ms = i64::try_from(relay_held_at_most.as_millis()).unwrap_or(i64::MAX);
    let now = Instant::now();
    let now_ms = clock().ok();
    let mut next: Option<Instant> = None;
    let mut waiting: HashMap<Lane, Instant> = HashMap::new();
    // The lanes whose backend was asked in this pass and couldn't take one.
    let mut untaken: HashSet<Lane> = HashSet::new();
    // The lanes of agents that start or leave, by what a message named them
    // by: one lookup a pass, however many messages wait for them.
    let mut unsettled: HashMap<String, Lane> = HashMap::new();
    let held_too_long = |held: &Held, since: Instant| {
        now.saturating_duration_since(since) >= relay_held_at_most
            && now_ms.is_some_and(|now_ms| {
                now_ms.saturating_sub(held.read_at_ms) >= relay_held_at_most_ms
            })
    };
    let (mut delivered, mut not_delivered) = (0_u64, 0_u64);
    let mut kept = VecDeque::with_capacity(slot.held.len());
    let mut changed = false;
    let latest = latest_results(&slot.held);
    for mut held in std::mem::take(&mut slot.held) {
        if changed {
            kept.push_back(held);
            continue;
        }
        if now_ms.is_some_and(|now_ms| held.expired(now_ms)) {
            continue;
        }
        let superseded =
            result_of(&held).is_some_and(|result| latest.get(&result) != Some(&held.entry_id));
        let given_up = held.lane().is_some_and(|lane| {
            untaken.contains(&lane)
                && slot
                    .untaken_since
                    .get(&lane)
                    .is_some_and(|since| held_too_long(&held, *since))
        });
        let named = held.named_message();
        let behind = named.as_ref().and_then(|named| {
            let lane = unsettled.get(named)?;
            Some((lane.clone(), *waiting.get(lane)?))
        });
        let mut decision = if superseded || given_up {
            refuse(state, consent, &held).await
        } else if let Some((lane, until)) = behind {
            Decision::Wait {
                recipient: Some(lane),
                until,
            }
        } else {
            decide(
                state, consent, generation, &mut held, budgets, &waiting, now,
            )
            .await
        };
        if let Decision::Untaken {
            recipient: Some(lane),
            until,
        } = &decision
        {
            let since = *slot.untaken_since.entry(lane.clone()).or_insert(now);
            untaken.insert(lane.clone());
            // Its backend isn't asked again in this pass, whoever is next.
            waiting.insert(lane.clone(), *until);
            if held_too_long(&held, since) {
                decision = refuse(state, consent, &held).await;
            }
        }
        match decision {
            Decision::Settle(outcome) => {
                match outcome {
                    ClientOutboxOutcomeV1::Delivered => {
                        delivered += 1;
                        if let Some(lane) = held.lane() {
                            slot.untaken_since.remove(&lane);
                        }
                    }
                    _ => not_delivered += 1,
                }
                slot.to_settle.push(ClientOutboxSettlementV1 {
                    entry_id: held.entry_id.clone(),
                    outcome,
                });
            }
            Decision::Wait { recipient, until } | Decision::Untaken { recipient, until } => {
                next = Some(next.map_or(until, |next| next.min(until)));
                if let Some(recipient) = recipient {
                    if let Some(named) = held.named_message() {
                        unsettled.insert(named, recipient.clone());
                    }
                    waiting.entry(recipient).or_insert(until);
                }
                kept.push_back(held);
            }
            Decision::Stop => {
                changed = true;
                kept.push_back(held);
            }
        }
    }
    slot.held = kept;
    if !slot.untaken_since.is_empty() {
        let lanes: HashSet<Lane> = slot.held.iter().filter_map(Held::lane).collect();
        slot.untaken_since.retain(|lane, _| lanes.contains(lane));
    }
    let held = u32::try_from(slot.held.len()).unwrap_or(u32::MAX);
    let waiting_now = waiting_for(&slot.held);
    state.client_links.update(&consent.profile_id, |link| {
        link.delivered = link.delivered.saturating_add(delivered);
        link.not_delivered = link.not_delivered.saturating_add(not_delivered);
        link.held = held;
        link.waiting = waiting_now;
    });
    (next, changed)
}

/// Whose result a held child's result is: its Run, the child that sent it
/// and the parent it names. One that names another sender or parent is
/// another's, so it never stands in for a genuine one.
fn result_of(held: &Held) -> Option<(String, String, String)> {
    let entry = held.entry.as_deref()?;
    let ClientOutboxContentV1::ChildResult { operation_id, .. } = &entry.content else {
        return None;
    };
    let parent = entry.recipient.key();
    Some((
        operation_id.as_str().to_owned(),
        entry.sender.agent_id.as_str().to_owned(),
        parent,
    ))
}

/// The entry ID of the latest held result of each Run, child and parent:
/// the one read last.
fn latest_results(held: &VecDeque<Held>) -> HashMap<(String, String, String), String> {
    held.iter()
        .filter_map(|held| Some((result_of(held)?, held.entry_id.clone())))
        .collect()
}

/// A page as this computer reads one: an epoch shaped as one, no more
/// entries than a page holds, no larger than a page may be, and a cursor
/// that moves on past what it returned.
fn bounded(page: ClientOutboxPageV1, after: u64) -> Result<ClientOutboxPageV1, LinkFailure> {
    let size = serde_json::to_vec(&page.entries).map_or(usize::MAX, |bytes| bytes.len());
    let moved_on = if page.entries.is_empty() {
        page.next_sequence >= after
    } else {
        page.next_sequence > after
    };
    let epoch = (16..=64).contains(&page.epoch.len())
        && page
            .epoch
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if page.schema_version != CLIENT_OUTBOX_SCHEMA_VERSION_V1
        || !epoch
        || page.entries.len() > CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1
        || size > CLIENT_OUTBOX_MAX_PAGE_BYTES_V1
        || !moved_on
    {
        return Err(LinkFailure::Malformed);
    }
    Ok(page)
}

/// This computer as the remote backends know it, kept once in the store.
/// Its label names no machine: "this computer" and four hex digits.
pub(super) async fn this_client(state: &ServiceState) -> Result<ClientOutboxClientV1, LinkFailure> {
    let client_id = random_id().map_err(|_| LinkFailure::Local)?;
    let candidate = ClientOutboxClientV1 {
        label: format!("this computer {}", &client_id[..4]),
        client_id,
    };
    state
        .store
        .client_link_client(&candidate)
        .await
        .map_err(|_| LinkFailure::Local)
}

/// The remote backends' outboxes over each profile's SSH, through
/// `dure-backend-client`, with this computer's Hmux in `config`.
pub(crate) struct SshOutboxes {
    pub(crate) config: RuntimeConfig,
}

impl RemoteOutboxes for SshOutboxes {
    fn open<'a>(
        &'a self,
        home: &'a Path,
        consent: &'a ClientLinkConsentV1,
    ) -> Boxed<'a, Result<Box<dyn RemoteOutbox>, LinkFailure>> {
        Box::pin(async move {
            let link = ProfileLink::open(
                home,
                &self.config,
                &consent.profile_id,
                |destination, pin| consent.holds_for(destination, pin),
                CLIENT_OUTBOX_CAPABILITY_V1,
            )
            .await?;
            Ok(Box::new(SshOutbox(link)) as Box<dyn RemoteOutbox>)
        })
    }
}

struct SshOutbox(ProfileLink);

/// One connection to a remote backend over its profile's SSH, through
/// `dure-backend-client`: what a link reads an outbox over, and what a
/// relay is delivered over.
pub(crate) struct ProfileLink {
    selected: SelectedProfile,
    required: Vec<&'static str>,
    connection: PersistentConnection,
    /// Whether the copies of the SSH materials made to connect are gone.
    released: bool,
}

// Do not carry an address, jump host or SSH diagnostic into the link state.
impl From<DureBackendTransportError> for LinkFailure {
    fn from(error: DureBackendTransportError) -> Self {
        if error.login_denied() {
            Self::LoginDenied
        } else if error.code() == dure_backend_client::SSH_AGENT_UNAVAILABLE_CODE {
            Self::Local
        } else {
            Self::Unreachable
        }
    }
}

/// How much longer than its wait a read may take to come back.
const READ_SLACK: Duration = Duration::from_secs(15);

impl ProfileLink {
    /// Connects to the backend `profile_id` reaches, reading the profile
    /// again: only while it points where `holds` says, and lists
    /// `capability`. `config` names this computer's Hmux, which carries a
    /// profile that follows an SSH config alias along its route.
    ///
    /// While the app is closed, park an Auto link without credentials
    /// locally so it doesn't keep trying a login that can't succeed.
    pub(crate) async fn open(
        home: &Path,
        config: &RuntimeConfig,
        profile_id: &str,
        holds: impl FnOnce(&ClientLinkDestinationV1, &str) -> bool,
        capability: &'static str,
    ) -> Result<Self, LinkFailure> {
        let selected = selected_profile(home, config, Some(profile_id))?;
        // Only where the consent was given for: the host, port and user, the
        // endpoint dialed there, or a later generation's in the same folder,
        // the backend expected, the key pinned.
        if !Reached::of(&selected).is_some_and(|now| holds(&now.destination, &now.host_key_pin)) {
            return Err(LinkFailure::Moved);
        }
        let required =
            required_capabilities(&selected, capability).map_err(|_| LinkFailure::Unsupported)?;
        require_ssh_login_at(
            &selected,
            std::env::var_os("SSH_AUTH_SOCK").as_deref(),
            crate::owner_write_access::account::home().as_deref(),
        )?;
        let deadline =
            Instant::now() + Duration::from_millis(effective_connect_timeout_ms(&selected.profile));
        let connection = PersistentConnection::connect(&selected, config, deadline).await?;
        Ok(Self {
            selected,
            required,
            connection,
            released: false,
        })
    }

    /// One request on the connection and the result its answer carries.
    pub(crate) async fn exchange(
        &mut self,
        operation: &str,
        body: &impl Serialize,
        wait: Duration,
    ) -> Result<serde_json::Value, LinkFailure> {
        let id = request_id().map_err(|_| LinkFailure::Local)?;
        let body = serde_json::to_value(body).map_err(|_| LinkFailure::Local)?;
        let source = serialize_request(&self.selected, &id, operation, &body, &self.required, None)
            .map_err(|_| LinkFailure::Local)?;
        let deadline = Instant::now() + wait + READ_SLACK;
        let answer = self.connection.exchange(&source, deadline).await?;
        if answer.len() > MAX_ANSWER_BYTES {
            return Err(LinkFailure::Malformed);
        }
        let answered =
            parse_response(&answer, &id, &self.selected, &self.required).map_err(|error| {
                failure_of(&answer, &id, &self.selected, &self.required, &error.code)
            })?;
        if !self.released {
            // The connection is up: the copies of the key and known hosts
            // it was started with aren't needed any more.
            self.connection.release_startup_materials();
            self.released = true;
        }
        Ok(answered.result)
    }
}

impl RemoteOutbox for SshOutbox {
    fn read<'a>(
        &'a mut self,
        request: &'a ClientOutboxReadRequestV1,
    ) -> Boxed<'a, Result<ClientOutboxPageV1, LinkFailure>> {
        Box::pin(async move {
            let result = self
                .0
                .exchange(
                    "client_outbox.read",
                    request,
                    Duration::from_millis(request.wait_ms),
                )
                .await?;
            serde_json::from_value(result).map_err(|_| LinkFailure::Malformed)
        })
    }

    fn settle<'a>(
        &'a mut self,
        request: &'a ClientOutboxSettleRequestV1,
    ) -> Boxed<'a, Result<(), LinkFailure>> {
        Box::pin(async move {
            let result = self
                .0
                .exchange("client_outbox.settle", request, Duration::ZERO)
                .await?;
            serde_json::from_value::<SettledV1>(result)
                .map(|_| ())
                .map_err(|_| LinkFailure::Malformed)
        })
    }
}

/// What a remote answers a settle with; only what this computer reads of it
/// is checked, so a newer remote may say more.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettledV1 {
    #[serde(rename = "schemaVersion")]
    _schema_version: u16,
    #[serde(rename = "results")]
    _results: Vec<ClientOutboxSettleResultV1>,
}

/// What a failed answer means here, by where the failure came from. A
/// well-formed refusal the expected backend sent for this read is the
/// remote's, whatever its code says; anything else is this computer's own
/// verdict on the answer.
fn failure_of(
    answer: &[u8],
    request_id: &str,
    selected: &SelectedProfile,
    required: &[&str],
    code: &str,
) -> LinkFailure {
    let refused = serde_json::from_slice::<WireResponse>(answer).is_ok_and(|frame| {
        frame.schema_version == 1
            && frame.api_version == BACKEND_PROTOCOL_API
            && frame.kind == BACKEND_ERROR_KIND
            && frame.request_id == request_id
            && frame.result.is_none()
            && frame.error.is_some()
            && validate_wire_backend(&frame.backend, selected, required).is_ok()
    });
    if refused {
        LinkFailure::Refused
    } else if code == "backend_transport_handshake_mismatch" {
        LinkFailure::Stale
    } else {
        LinkFailure::Malformed
    }
}

#[cfg(test)]
mod tests {
    use dure_backend_client::ProfileEndpoint;
    use dure_backend_client::test_support::ssh_selected;
    use serde_json::json;

    use super::*;

    fn frame(selected: &SelectedProfile, kind: &str, code: &str) -> Vec<u8> {
        let expected = &selected.profile.expected;
        serde_json::to_vec(&json!({
            "schemaVersion": 1,
            "apiVersion": BACKEND_PROTOCOL_API,
            "kind": kind,
            "requestId": "request-1",
            "backend": {
                "id": expected.backend_id,
                "generation": expected.generation,
                "protocol": { "major": 1, "minor": 0 },
                "capabilities": expected.capabilities,
                "observedAtMs": dure_backend_client::now_ms().unwrap(),
            },
            "error": { "code": code, "message": "no" },
        }))
        .unwrap()
    }

    /// A refusal the backend sent is a refusal, even one that borrows this
    /// computer's own words; only this computer's verdicts are stale or
    /// malformed.
    #[test]
    fn a_failure_is_told_by_where_it_came_from() {
        let selected = ssh_selected(ProfileEndpoint::Tcp {
            host: "127.0.0.1".into(),
            port: 4681,
        });
        let mismatch = "backend_transport_handshake_mismatch";
        for code in ["backend_busy", "client_outbox_clients_full", mismatch] {
            let answer = frame(&selected, BACKEND_ERROR_KIND, code);
            assert_eq!(
                failure_of(&answer, "request-1", &selected, &[], code),
                LinkFailure::Refused,
                "{code}"
            );
        }
        let elsewhere = frame(&selected, BACKEND_ERROR_KIND, "backend_busy");
        assert_eq!(
            failure_of(&elsewhere, "request-2", &selected, &[], mismatch),
            LinkFailure::Stale
        );
        assert_eq!(
            failure_of(b"not json", "request-1", &selected, &[], mismatch),
            LinkFailure::Stale
        );
        assert_eq!(
            failure_of(
                b"not json",
                "request-1",
                &selected,
                &[],
                "backend_transport_malformed_response"
            ),
            LinkFailure::Malformed
        );
    }

    #[test]
    fn a_page_is_read_only_within_its_bounds() {
        let page = |epoch: &str, entries: usize, next_sequence| ClientOutboxPageV1 {
            schema_version: 1,
            epoch: epoch.into(),
            entries: vec![json!({ "entryId": "x" }); entries],
            next_sequence,
            more: false,
        };
        let epoch = "e".repeat(32);
        assert!(bounded(page(&epoch, 1, 4), 3).is_ok());
        assert!(bounded(page(&epoch, 0, 3), 3).is_ok());
        for (bad, after) in [
            (page(&epoch, 1, 3), 3),
            (page(&epoch, 0, 2), 3),
            (page(&epoch, CLIENT_OUTBOX_MAX_PAGE_ENTRIES_V1 + 1, 20), 0),
            (page("EPOCH-not-hex-xx", 0, 0), 0),
            (page("abc", 0, 0), 0),
        ] {
            assert_eq!(bounded(bad, after), Err(LinkFailure::Malformed));
        }
    }
}
