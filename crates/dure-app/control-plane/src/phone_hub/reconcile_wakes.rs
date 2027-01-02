//! Silent background wakes that tell paired phones to re-check which alerts
//! from this computer still stand (#5689).
//!
//! # Invariants
//!
//! - **Not an alert**: wakes stay out of `AlertOwner::told`, `alerts.json` and
//!   `phone_alert_not_sent`. They carry no retry loop of their own; the next
//!   settled alert plans the next wake.
//! - **One cancellation rule**: a planned wake for a phone falls away only
//!   when that phone asks this computer for the state covering the settled
//!   alert (`HubRequest::Catalog` for agent alerts, first-page personal DM
//!   `Recent` for Work messages and summaries) *after* the settlement, never
//!   when a new alert is sent.
//! - **One spacing**: at most one wake per phone every 30 minutes (matching
//!   the push service's `hubReconciles` refill), honoring `Retry-After` on 429.
//! - **In-memory only**: forgetting open alerts on restart is acceptable; the
//!   phone's own foreground/extension reconciliation covers reopen.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use dure_phone_hub::alerts::{Alert, AlertWakeObserver, Approval, Occasion, Producer};
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::push::{PushService, WakeOutcome, send_reconcile_wake};
use dure_team::conversation::ConversationKind;
use dure_team::host::RecentPage;
use hmux_session_protocol::{AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle};
use tokio::sync::Notify;
use tokio::time::Instant;

/// Quiet wait after a settlement so nearby settlements coalesce into one wake.
pub(super) const DEBOUNCE: Duration = Duration::from_secs(20);
/// Upper bound on coalescing from the first un-woken settlement.
pub(super) const MAX_COALESCE: Duration = Duration::from_secs(60);
/// Minimum interval between wakes for one phone from this computer (matches
/// `hubReconciles: per(2, HOUR)` in `mobile/push-service/limits.mjs`).
pub(super) const MIN_SPACING: Duration = Duration::from_secs(30 * 60);
/// Open alerts older than this are dropped from memory.
const OPEN_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// Upper bound on `Retry-After` from the push service so a huge or malformed
/// header can never overflow `Instant` or permanently mute wakes.
const MAX_RETRY_AFTER: Duration = OPEN_TTL;
/// Bounded open-alert memory per paired phone.
const MAX_OPEN_PER_PHONE: usize = 64;

/// Kind of non-ID'd wait alert recorded for a phone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) enum WaitKind {
    Approval,
    Input,
    /// Desktop screen maps both input and sign-in alerts onto `PushKind::Input`;
    /// treat it as settled only when `InputRequired` clears, regardless of login gate.
    InputOrSignIn,
    SignIn,
    Failure,
}

/// One alert delivered to a paired phone whose resolution this computer can
/// authoritatively observe.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub(crate) enum OpenAlert {
    TerminalApproval {
        key: String,
        terminal_epoch: String,
        attention_id: String,
    },
    ChatApproval {
        key: String,
        interaction_session_id: String,
        request_id: String,
    },
    Wait {
        key: String,
        kind: WaitKind,
        terminal_epoch: Option<String>,
        attention_id: Option<String>,
    },
    Limit {
        key: String,
        waiting: bool,
    },
    Answer {
        agent_id: String,
        terminal_epoch: String,
        turns: u64,
    },
    Kept {
        conversation: String,
        seq: u64,
    },
    Summary {
        conversation: String,
        seq: u64,
    },
}

impl OpenAlert {
    fn is_personal(&self) -> bool {
        matches!(self, Self::Kept { .. } | Self::Summary { .. })
    }

    /// Extracts the trackable matter of an `Alert` raised through
    /// `AlertOwner::raise`, if this computer can observe its settlement.
    pub(crate) fn from_alert(alert: &Alert, from: Producer) -> Option<Self> {
        let key = alert.about.as_ref()?.key.as_str().to_owned();
        let (terminal_epoch, attention_id) = parse_episode_ids(&alert.event_id, &key);
        match &alert.occasion {
            Occasion::Approval {
                answer: Some(Approval::Terminal(host)),
            } => Some(Self::TerminalApproval {
                key,
                terminal_epoch: host.terminal_epoch.as_str().to_owned(),
                attention_id: host.attention_id.as_str().to_owned(),
            }),
            Occasion::Approval {
                answer: Some(Approval::Chat(chat)),
            } => Some(Self::ChatApproval {
                key,
                interaction_session_id: chat.interaction_session_id.as_str().to_owned(),
                request_id: chat.request_id.as_str().to_owned(),
            }),
            Occasion::Approval { answer: None } => Some(Self::Wait {
                key,
                kind: WaitKind::Approval,
                terminal_epoch,
                attention_id,
            }),
            Occasion::Question => Some(Self::Wait {
                key,
                kind: match from {
                    Producer::Watch => WaitKind::Input,
                    Producer::Screen => WaitKind::InputOrSignIn,
                },
                terminal_epoch,
                attention_id,
            }),
            Occasion::SignIn => Some(Self::Wait {
                key,
                kind: WaitKind::SignIn,
                terminal_epoch,
                attention_id,
            }),
            Occasion::Failure => Some(Self::Wait {
                key,
                kind: WaitKind::Failure,
                terminal_epoch,
                attention_id,
            }),
            Occasion::TurnFinished { .. } | Occasion::Notice(_) => None,
        }
    }
}

/// Parses `<epoch>` and `<attention_id>` from `hmux:<key>:<epoch>:attention:<attention_id>`.
fn parse_episode_ids(event_id: &str, key: &str) -> (Option<String>, Option<String>) {
    let Some(rest) = event_id
        .strip_prefix("hmux:")
        .and_then(|s| s.strip_prefix(key))
        .and_then(|s| s.strip_prefix(':'))
    else {
        return (None, None);
    };
    let Some((epoch, attention)) = rest.split_once(":attention:") else {
        return (None, None);
    };
    if epoch.is_empty() || attention.is_empty() {
        return (None, None);
    }
    (Some(epoch.to_owned()), Some(attention.to_owned()))
}

/// Snapshot of one agent as observed by the hub watch (`watch.rs`).
#[derive(Clone, Debug)]
pub(crate) struct AgentObservation<'a> {
    pub(crate) key: &'a str,
    pub(crate) is_chat: bool,
    pub(crate) interaction_session_id: Option<&'a str>,
    pub(crate) lifecycle: AgentRuntimeLifecycle,
    pub(crate) activity: AgentRuntimeActivity,
    pub(crate) attention: AgentRuntimeAttention,
    pub(crate) signed_out: bool,
    pub(crate) background_work: bool,
    pub(crate) terminal_epoch: &'a str,
    pub(crate) attention_id: Option<&'a str>,
    pub(crate) at_limit: bool,
}

/// One in-flight phone answer currently being written to a terminal or Chat
/// agent, tracked before the write so a concurrent watch observation cannot
/// schedule a self-wake for the acting phone.
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
enum InFlightAnswer {
    Terminal {
        session_id: String,
        attention_id: String,
        is_approval: bool,
    },
    Chat {
        agent_id: String,
        request_id: String,
    },
}

impl InFlightAnswer {
    fn matches(&self, alert: &OpenAlert) -> bool {
        match self {
            Self::Terminal {
                session_id,
                attention_id,
                is_approval,
            } => match alert {
                OpenAlert::TerminalApproval {
                    key,
                    attention_id: aid,
                    ..
                } if *is_approval => key == session_id && aid == attention_id,
                OpenAlert::Wait {
                    key,
                    kind,
                    attention_id: aid,
                    ..
                } => {
                    let kind_matches = if *is_approval {
                        *kind == WaitKind::Approval
                    } else {
                        matches!(*kind, WaitKind::Input | WaitKind::InputOrSignIn)
                    };
                    let id_matches = aid.as_deref().is_none_or(|id| id == attention_id);
                    key == session_id && kind_matches && id_matches
                }
                _ => false,
            },
            Self::Chat {
                agent_id,
                request_id,
            } => match alert {
                OpenAlert::ChatApproval {
                    key,
                    request_id: rid,
                    ..
                } => key == agent_id && rid == request_id,
                OpenAlert::Wait {
                    key,
                    kind: WaitKind::Approval | WaitKind::Input | WaitKind::InputOrSignIn,
                    attention_id: aid,
                    ..
                } => {
                    let id_matches = aid.as_deref().is_none_or(|id| id == request_id);
                    key == agent_id && id_matches
                }
                _ => false,
            },
        }
    }
}

impl OpenAlert {
    fn settled_by_agent(&self, obs: &AgentObservation<'_>) -> bool {
        match self {
            Self::TerminalApproval {
                key,
                terminal_epoch,
                attention_id,
            } => {
                if key != obs.key {
                    return false;
                }
                obs.is_chat
                    || obs.lifecycle != AgentRuntimeLifecycle::Running
                    || obs.attention != AgentRuntimeAttention::ApprovalRequired
                    || (!obs.terminal_epoch.is_empty() && obs.terminal_epoch != terminal_epoch)
                    || obs
                        .attention_id
                        .is_some_and(|current| current != attention_id.as_str())
            }
            Self::ChatApproval {
                key,
                interaction_session_id,
                request_id,
            } => {
                if key != obs.key {
                    return false;
                }
                !obs.is_chat
                    || obs.lifecycle != AgentRuntimeLifecycle::Running
                    || obs.attention != AgentRuntimeAttention::ApprovalRequired
                    || obs
                        .interaction_session_id
                        .is_some_and(|cur| cur != interaction_session_id)
                    || obs
                        .attention_id
                        .is_some_and(|current| current != request_id.as_str())
            }
            Self::Wait {
                key,
                kind,
                terminal_epoch,
                attention_id,
            } => {
                if key != obs.key {
                    return false;
                }
                let epoch_changed = terminal_epoch
                    .as_deref()
                    .filter(|e| !e.is_empty())
                    .is_some_and(|e| !obs.terminal_epoch.is_empty() && obs.terminal_epoch != e);
                let id_changed = attention_id
                    .as_deref()
                    .zip(obs.attention_id)
                    .is_some_and(|(alerted, current)| alerted != current);
                match kind {
                    WaitKind::Approval => {
                        epoch_changed
                            || obs.lifecycle != AgentRuntimeLifecycle::Running
                            || obs.attention != AgentRuntimeAttention::ApprovalRequired
                            || id_changed
                    }
                    WaitKind::Input => {
                        epoch_changed
                            || obs.lifecycle != AgentRuntimeLifecycle::Running
                            || obs.attention != AgentRuntimeAttention::InputRequired
                            || obs.signed_out
                            || id_changed
                    }
                    WaitKind::InputOrSignIn => {
                        epoch_changed
                            || obs.lifecycle != AgentRuntimeLifecycle::Running
                            || obs.attention != AgentRuntimeAttention::InputRequired
                            || id_changed
                    }
                    WaitKind::SignIn => {
                        epoch_changed
                            || obs.lifecycle != AgentRuntimeLifecycle::Running
                            || obs.attention != AgentRuntimeAttention::InputRequired
                            || !obs.signed_out
                    }
                    // Matches phone withdrawal rules: an exited agent keeps its failure alert.
                    WaitKind::Failure => {
                        epoch_changed
                            || (obs.lifecycle == AgentRuntimeLifecycle::Running
                                && obs.attention != AgentRuntimeAttention::Error
                                && !obs.at_limit)
                    }
                }
            }
            Self::Limit { key, waiting } => {
                if key != obs.key {
                    return false;
                }
                if *waiting {
                    obs.lifecycle == AgentRuntimeLifecycle::Running
                        && obs.activity == AgentRuntimeActivity::Working
                        && !obs.background_work
                        && obs.attention == AgentRuntimeAttention::None
                } else {
                    !obs.at_limit
                        && obs.lifecycle == AgentRuntimeLifecycle::Running
                        && !matches!(
                            obs.attention,
                            AgentRuntimeAttention::Error | AgentRuntimeAttention::InputRequired
                        )
                }
            }
            Self::Answer { .. } | Self::Kept { .. } | Self::Summary { .. } => false,
        }
    }

    fn dropped_on_chat_left(&self, agent_id: &str) -> bool {
        match self {
            Self::ChatApproval { key, .. } => key == agent_id,
            Self::Wait { key, .. } => key == agent_id,
            Self::Limit { key, .. } => key == agent_id,
            _ => false,
        }
    }

    fn settled_by_read(&self, agent_id: &str, terminal_epoch: &str, read_through: u64) -> bool {
        matches!(
            self,
            Self::Answer {
                agent_id: a,
                terminal_epoch: ep,
                turns,
            } if a == agent_id && ep == terminal_epoch && read_through >= *turns
        )
    }

    fn settled_by_personal(&self, page: &RecentPage) -> bool {
        match self {
            Self::Kept { conversation, seq } => page.items.iter().any(|row| {
                row.kind == ConversationKind::Dm
                    && row.conversation.as_str() == conversation
                    && row.newest.as_ref().is_some_and(|n| n.seq >= *seq)
                    && row.last_read_seq >= *seq
                    && row.asking == 0
            }),
            Self::Summary { conversation, seq } => {
                if page.next.is_some() {
                    return false;
                }
                let anchor_settled = page.items.iter().any(|row| {
                    row.kind == ConversationKind::Dm
                        && row.conversation.as_str() == conversation
                        && row.newest.as_ref().is_some_and(|n| n.seq >= *seq)
                        && row.last_read_seq >= *seq
                        && row.asking == 0
                });
                anchor_settled
                    && page
                        .items
                        .iter()
                        .filter(|row| row.kind == ConversationKind::Dm)
                        .all(|row| row.unread == 0 && row.asking == 0)
            }
            _ => false,
        }
    }
}

/// Transport boundary for sending a single reconcile wake.
trait WakeSender: Send + Sync {
    fn send(
        &self,
        device_id: String,
        event_id: String,
    ) -> Pin<Box<dyn Future<Output = WakeOutcome> + Send>>;
}

/// Production sender backed by the hub's current `DeviceRegistry` and `PushService`.
struct HubWakeSender {
    push: Arc<PushService>,
    registry: Mutex<Option<Arc<DeviceRegistry>>>,
}

impl HubWakeSender {
    fn set_registry(&self, registry: Option<Arc<DeviceRegistry>>) {
        *self.registry.lock().unwrap_or_else(PoisonError::into_inner) = registry;
    }
}

impl WakeSender for HubWakeSender {
    fn send(
        &self,
        device_id: String,
        event_id: String,
    ) -> Pin<Box<dyn Future<Output = WakeOutcome> + Send>> {
        let registry = self
            .registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let push = Arc::clone(&self.push);
        Box::pin(async move {
            let Some(registry) = registry else {
                return WakeOutcome::Skipped;
            };
            send_reconcile_wake(registry, push, device_id, event_id).await
        })
    }
}

#[derive(Clone, Copy)]
struct Config {
    debounce: Duration,
    max_coalesce: Duration,
    min_spacing: Duration,
    open_ttl: Duration,
    max_open_per_phone: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            debounce: DEBOUNCE,
            max_coalesce: MAX_COALESCE,
            min_spacing: MIN_SPACING,
            open_ttl: OPEN_TTL,
            max_open_per_phone: MAX_OPEN_PER_PHONE,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct PendingWake {
    first_settled_at: Instant,
    due_at: Instant,
}

#[derive(Default)]
struct PhoneState {
    open: VecDeque<(OpenAlert, Instant)>,
    pending: Option<PendingWake>,
    /// Wall-monotonic time of the newest catalog-side settlement waiting on
    /// this wake. Cancelled only by `phone_read_catalog` started at or after it.
    pending_catalog_at: Option<std::time::Instant>,
    /// Wall-monotonic time of the newest personal-workspace settlement (`Kept`
    /// / `Summary`) waiting on this wake. Survives catalog-only reads and is
    /// cancelled only by `phone_read_personal` started at or after it.
    pending_personal_at: Option<std::time::Instant>,
    next_allowed_at: Option<Instant>,
    /// Counted per target so overlapping calls for the same request balance cleanly.
    in_flight_answers: HashMap<InFlightAnswer, usize>,
}

impl PhoneState {
    fn prune_open(&mut self, now: Instant, ttl: Duration) {
        self.open
            .retain(|(_, recorded)| now.saturating_duration_since(*recorded) < ttl);
    }

    fn record(&mut self, alert: OpenAlert, now: Instant, ttl: Duration, max: usize) {
        self.prune_open(now, ttl);
        if let Some(pos) = self
            .open
            .iter()
            .position(|(existing, _)| existing == &alert)
        {
            self.open.remove(pos);
        }
        self.open.push_back((alert, now));
        while self.open.len() > max {
            self.open.pop_front();
        }
    }

    fn suppressed_by_in_flight_answer(&self, alert: &OpenAlert) -> bool {
        self.in_flight_answers
            .keys()
            .any(|answer| answer.matches(alert))
    }

    fn plan_wake(
        &mut self,
        now: Instant,
        wall_now: std::time::Instant,
        settled_catalog: bool,
        settled_personal: bool,
        config: Config,
    ) {
        if settled_catalog {
            self.pending_catalog_at = Some(
                self.pending_catalog_at
                    .map_or(wall_now, |prev| prev.max(wall_now)),
            );
        }
        if settled_personal {
            self.pending_personal_at = Some(
                self.pending_personal_at
                    .map_or(wall_now, |prev| prev.max(wall_now)),
            );
        }
        let floor = self.next_allowed_at.unwrap_or(now);
        match &mut self.pending {
            Some(pending) => {
                let desired =
                    (now + config.debounce).min(pending.first_settled_at + config.max_coalesce);
                pending.due_at = desired.max(floor);
            }
            None => {
                self.pending = Some(PendingWake {
                    first_settled_at: now,
                    due_at: (now + config.debounce).max(floor),
                });
            }
        }
    }

    fn clear_pending(&mut self) -> bool {
        self.pending_catalog_at = None;
        self.pending_personal_at = None;
        self.pending.take().is_some()
    }
}

#[derive(Default)]
struct WakeState {
    closed: bool,
    phones: HashMap<String, PhoneState>,
    in_flight: HashSet<String>,
}

enum NextAction {
    Closed,
    Idle,
    WaitUntil(Instant),
    Send(Vec<(String, String)>),
}

/// Tracks open alerts per paired phone and schedules coalesced, rate-limited
/// silent background wakes when alerts settle on another device.
pub(crate) struct ReconcileWakes {
    config: Config,
    state: Mutex<WakeState>,
    changed: Arc<Notify>,
    sender: Arc<dyn WakeSender>,
    hub_sender: Option<Arc<HubWakeSender>>,
}

impl Drop for ReconcileWakes {
    fn drop(&mut self) {
        self.changed.notify_one();
    }
}

impl ReconcileWakes {
    /// Creates a wake scheduler backed by `push` and starts its background
    /// timer task (which stops automatically when closed or dropped).
    pub(crate) fn new(push: Arc<PushService>) -> Arc<Self> {
        let hub_sender = Arc::new(HubWakeSender {
            push,
            registry: Mutex::new(None),
        });
        let sender: Arc<dyn WakeSender> = Arc::clone(&hub_sender) as Arc<dyn WakeSender>;
        let wakes = Arc::new(Self {
            config: Config::default(),
            state: Mutex::default(),
            changed: Arc::new(Notify::new()),
            sender,
            hub_sender: Some(hub_sender),
        });
        spawn_scheduler(&wakes);
        wakes
    }

    /// Updates the `DeviceRegistry` used when sending wakes.
    pub(crate) fn set_registry(&self, registry: Option<Arc<DeviceRegistry>>) {
        if let Some(hub_sender) = &self.hub_sender {
            hub_sender.set_registry(registry);
        }
    }

    fn state(&self) -> MutexGuard<'_, WakeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records that `alert` was actually accepted by the push service
    /// (`Delivery::Delivered`) for each phone in `phones`.
    ///
    /// Delivering a new alert never cancels an existing planned wake: the new
    /// alert may never be displayed or its extension may time out before
    /// reconciling earlier alerts.
    pub(crate) fn record_delivered(&self, alert: OpenAlert, phones: &[String]) {
        if phones.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut state = self.state();
        if state.closed {
            return;
        }
        for device_id in phones {
            state.phones.entry(device_id.clone()).or_default().record(
                alert.clone(),
                now,
                self.config.open_ttl,
                self.config.max_open_per_phone,
            );
        }
    }

    /// Observes an authoritative agent reading from `watch.rs` and schedules
    /// wakes for phones whose open alerts are now settled (skipping any phone
    /// with an in-flight answer for that exact settled alert).
    pub(crate) fn observe_agent(&self, obs: &AgentObservation<'_>) {
        let now = Instant::now();
        let wall_now = std::time::Instant::now();
        let mut planned = false;
        let mut state = self.state();
        if state.closed {
            return;
        }
        for phone in state.phones.values_mut() {
            phone.prune_open(now, self.config.open_ttl);
            let mut should_wake = false;
            let mut idx = 0;
            while idx < phone.open.len() {
                if phone.open[idx].0.settled_by_agent(obs) {
                    let (alert, _) = phone.open.remove(idx).expect("index in bounds");
                    if !phone.suppressed_by_in_flight_answer(&alert) {
                        should_wake = true;
                    }
                } else {
                    idx += 1;
                }
            }
            if should_wake {
                phone.plan_wake(now, wall_now, true, false, self.config);
                planned = true;
            }
        }
        drop(state);
        if planned {
            self.changed.notify_one();
        }
    }

    /// Drops open alerts for a local chat agent that left the runtime without
    /// planning a wake: when an agent disappears from the catalog, the phone
    /// fails closed and cannot withdraw its alert anyway.
    pub(crate) fn observe_chat_left(&self, agent_id: &str) {
        let mut state = self.state();
        for phone in state.phones.values_mut() {
            phone
                .open
                .retain(|(alert, _)| !alert.dropped_on_chat_left(agent_id));
        }
    }

    /// Observes that an agent's read mark stood at `read_through` in
    /// `terminal_epoch`. Excludes `acting_phone` (if any) from being woken.
    pub(crate) fn observe_agent_read(
        &self,
        agent_id: &str,
        terminal_epoch: &str,
        read_through: u64,
        acting_phone: Option<&str>,
    ) {
        self.settle_where(
            |alert| alert.settled_by_read(agent_id, terminal_epoch, read_through),
            |device_id, _| acting_phone == Some(device_id),
        );
    }

    /// Whether any phone currently holds an open `Kept` alert for
    /// `conversation` or any open `Summary` alert.
    pub(crate) fn has_open_personal_for(&self, conversation: &str) -> bool {
        let now = Instant::now();
        let state = self.state();
        state.phones.values().any(|phone| {
            phone.open.iter().any(|(alert, recorded)| {
                now.saturating_duration_since(*recorded) < self.config.open_ttl
                    && match alert {
                        OpenAlert::Summary { .. } => true,
                        OpenAlert::Kept {
                            conversation: c, ..
                        } => c == conversation,
                        _ => false,
                    }
            })
        })
    }

    /// Whether any phone currently holds any open personal alert (`Kept` or `Summary`).
    pub(crate) fn has_any_open_personal(&self) -> bool {
        let now = Instant::now();
        let state = self.state();
        state.phones.values().any(|phone| {
            phone.open.iter().any(|(alert, recorded)| {
                now.saturating_duration_since(*recorded) < self.config.open_ttl
                    && matches!(alert, OpenAlert::Kept { .. } | OpenAlert::Summary { .. })
            })
        })
    }

    /// Observes a fresh `Query::Recent { kinds: [Dm], after: None }` snapshot
    /// of this computer's personal workspace and schedules wakes for phones
    /// whose personal alerts are now settled.
    ///
    /// When `acting_phone` acted on `acted_conversation`, only alerts for that
    /// conversation (or a `Summary` settled by that action) are excluded from
    /// waking `acting_phone`; unrelated settled conversations still wake it.
    pub(crate) fn observe_personal_recent(
        &self,
        page: &RecentPage,
        acting_phone: Option<&str>,
        acted_conversation: Option<&str>,
    ) {
        self.settle_where(
            |alert| alert.settled_by_personal(page),
            |device_id, alert| {
                if acting_phone != Some(device_id) {
                    return false;
                }
                match (acted_conversation, alert) {
                    (Some(acted), OpenAlert::Kept { conversation, .. }) => conversation == acted,
                    (_, OpenAlert::Summary { .. }) => true,
                    (None, OpenAlert::Kept { .. }) => true,
                    _ => false,
                }
            },
        );
    }

    fn begin_answer(&self, device_id: &str, answer: InFlightAnswer) {
        let mut state = self.state();
        if state.closed {
            return;
        }
        let phone = state.phones.entry(device_id.to_owned()).or_default();
        *phone.in_flight_answers.entry(answer).or_insert(0) += 1;
    }

    fn finish_answer(&self, device_id: &str, answer: InFlightAnswer, applied: bool) {
        let mut state = self.state();
        let Some(phone) = state.phones.get_mut(device_id) else {
            return;
        };
        if let Some(count) = phone.in_flight_answers.get_mut(&answer) {
            if *count <= 1 {
                phone.in_flight_answers.remove(&answer);
            } else {
                *count -= 1;
            }
        }
        if applied {
            phone.open.retain(|(alert, _)| !answer.matches(alert));
        }
    }

    /// Removes a revoked phone's open alerts and cancels any planned wake.
    pub(crate) fn forget_phone(&self, device_id: &str) {
        let mut state = self.state();
        if state.phones.remove(device_id).is_some() {
            drop(state);
            self.changed.notify_one();
        }
    }

    /// Clears all open alerts and planned wakes (e.g. no phones left).
    pub(crate) fn clear(&self) {
        let mut state = self.state();
        state.phones.clear();
        drop(state);
        self.changed.notify_one();
    }

    /// Stops the scheduler task and clears in-memory state.
    pub(crate) fn close(&self) {
        let mut state = self.state();
        state.closed = true;
        state.phones.clear();
        drop(state);
        self.changed.notify_one();
    }

    fn settle_where(
        &self,
        mut matches: impl FnMut(&OpenAlert) -> bool,
        mut exclude_wake: impl FnMut(&str, &OpenAlert) -> bool,
    ) {
        let now = Instant::now();
        let wall_now = std::time::Instant::now();
        let mut planned = false;
        let mut state = self.state();
        if state.closed {
            return;
        }
        for (device_id, phone) in &mut state.phones {
            phone.prune_open(now, self.config.open_ttl);
            let mut settled_catalog = false;
            let mut settled_personal = false;
            let mut idx = 0;
            while idx < phone.open.len() {
                if matches(&phone.open[idx].0) {
                    let (alert, _) = phone.open.remove(idx).expect("index in bounds");
                    if !exclude_wake(device_id.as_str(), &alert) {
                        if alert.is_personal() {
                            settled_personal = true;
                        } else {
                            settled_catalog = true;
                        }
                    }
                } else {
                    idx += 1;
                }
            }
            if settled_catalog || settled_personal {
                phone.plan_wake(
                    now,
                    wall_now,
                    settled_catalog,
                    settled_personal,
                    self.config,
                );
                planned = true;
            }
        }
        drop(state);
        if planned {
            self.changed.notify_one();
        }
    }

    fn next_action(&self, now: Instant) -> NextAction {
        let mut state = self.state();
        if state.closed {
            return NextAction::Closed;
        }
        let WakeState {
            phones, in_flight, ..
        } = &mut *state;
        let mut due = Vec::new();
        let mut earliest: Option<Instant> = None;
        for (device_id, phone) in phones.iter_mut() {
            if in_flight.contains(device_id) {
                continue;
            }
            let Some(pending) = phone.pending else {
                continue;
            };
            if pending.due_at <= now {
                // Popped before sending so a failure never loops on its own.
                phone.clear_pending();
                due.push(device_id.clone());
            } else {
                earliest = Some(match earliest {
                    Some(cur) => cur.min(pending.due_at),
                    None => pending.due_at,
                });
            }
        }
        if !due.is_empty() {
            let mut sends = Vec::with_capacity(due.len());
            for device_id in due {
                in_flight.insert(device_id.clone());
                sends.push((device_id, next_event_id()));
            }
            return NextAction::Send(sends);
        }
        match earliest {
            Some(at) => NextAction::WaitUntil(at),
            None => NextAction::Idle,
        }
    }

    fn finish_send(&self, device_id: &str, outcome: WakeOutcome, now: Instant) {
        let mut state = self.state();
        state.in_flight.remove(device_id);
        if state.closed {
            return;
        }
        if let Some(phone) = state.phones.get_mut(device_id) {
            match outcome {
                WakeOutcome::Sent | WakeOutcome::UnsupportedKind => {
                    if let Some(allowed) = now.checked_add(self.config.min_spacing) {
                        phone.next_allowed_at = Some(
                            phone
                                .next_allowed_at
                                .map_or(allowed, |prev| prev.max(allowed)),
                        );
                        if let Some(pending) = &mut phone.pending {
                            pending.due_at = pending.due_at.max(allowed);
                        }
                    }
                }
                WakeOutcome::RateLimited(retry_after) => {
                    let wait = retry_after
                        .filter(|wait| !wait.is_zero())
                        .map_or(self.config.min_spacing, |wait| wait.min(MAX_RETRY_AFTER));
                    if let Some(allowed) = now.checked_add(wait) {
                        phone.next_allowed_at = Some(
                            phone
                                .next_allowed_at
                                .map_or(allowed, |prev| prev.max(allowed)),
                        );
                        if let Some(pending) = &mut phone.pending {
                            pending.due_at = pending.due_at.max(allowed);
                        }
                    }
                }
                WakeOutcome::Retired => {
                    phone.open.clear();
                    phone.clear_pending();
                }
                WakeOutcome::Skipped | WakeOutcome::Refused => {}
            }
        }
        drop(state);
        self.changed.notify_one();
    }
}

impl AlertWakeObserver for ReconcileWakes {
    /// Cancels catalog-backed wakes only when this catalog read began at or
    /// after the newest catalog settlement; keeps wakes for newer settlements
    /// and for Work personal messages (`Kept`/`Summary`) that the catalog does
    /// not carry. Still-open alerts stay tracked.
    fn phone_read_catalog(&self, device_id: &str, asked_at: std::time::Instant) {
        let mut state = self.state();
        if let Some(phone) = state.phones.get_mut(device_id) {
            if phone
                .pending_catalog_at
                .is_some_and(|settled| settled <= asked_at)
            {
                phone.pending_catalog_at = None;
            }
            if phone.pending_catalog_at.is_none()
                && phone.pending_personal_at.is_none()
                && phone.pending.take().is_some()
            {
                drop(state);
                self.changed.notify_one();
            }
        }
    }

    /// Cancels Work personal-message wakes (`Kept`/`Summary`) only when this
    /// first-page DM `recent` read began at or after the newest personal
    /// settlement.
    fn phone_read_personal(&self, device_id: &str, asked_at: std::time::Instant) {
        let mut state = self.state();
        if let Some(phone) = state.phones.get_mut(device_id) {
            if phone
                .pending_personal_at
                .is_some_and(|settled| settled <= asked_at)
            {
                phone.pending_personal_at = None;
            }
            if phone.pending_catalog_at.is_none()
                && phone.pending_personal_at.is_none()
                && phone.pending.take().is_some()
            {
                drop(state);
                self.changed.notify_one();
            }
        }
    }

    fn begin_terminal_answer(
        &self,
        device_id: &str,
        session_id: &str,
        attention_id: &str,
        is_approval: bool,
    ) {
        self.begin_answer(
            device_id,
            InFlightAnswer::Terminal {
                session_id: session_id.to_owned(),
                attention_id: attention_id.to_owned(),
                is_approval,
            },
        );
    }

    fn finish_terminal_answer(
        &self,
        device_id: &str,
        session_id: &str,
        attention_id: &str,
        is_approval: bool,
        applied: bool,
    ) {
        self.finish_answer(
            device_id,
            InFlightAnswer::Terminal {
                session_id: session_id.to_owned(),
                attention_id: attention_id.to_owned(),
                is_approval,
            },
            applied,
        );
    }

    fn begin_chat_answer(&self, device_id: &str, agent_id: &str, request_id: &str) {
        self.begin_answer(
            device_id,
            InFlightAnswer::Chat {
                agent_id: agent_id.to_owned(),
                request_id: request_id.to_owned(),
            },
        );
    }

    fn finish_chat_answer(&self, device_id: &str, agent_id: &str, request_id: &str, applied: bool) {
        self.finish_answer(
            device_id,
            InFlightAnswer::Chat {
                agent_id: agent_id.to_owned(),
                request_id: request_id.to_owned(),
            },
            applied,
        );
    }
}

fn spawn_scheduler(wakes: &Arc<ReconcileWakes>) {
    let weak: Weak<ReconcileWakes> = Arc::downgrade(wakes);
    let changed = Arc::clone(&wakes.changed);
    tokio::spawn(async move {
        loop {
            let notified = changed.notified();
            tokio::pin!(notified);
            // Register before inspecting state so no notification is missed.
            notified.as_mut().enable();
            let action = {
                let Some(wakes) = weak.upgrade() else {
                    return;
                };
                wakes.next_action(Instant::now())
            };
            match action {
                NextAction::Closed => return,
                NextAction::Idle => notified.await,
                NextAction::WaitUntil(deadline) => {
                    tokio::select! {
                        () = tokio::time::sleep_until(deadline) => {}
                        () = notified => {}
                    }
                }
                NextAction::Send(sends) => {
                    let Some(wakes) = weak.upgrade() else {
                        return;
                    };
                    for (device_id, event_id) in sends {
                        let wakes = Arc::clone(&wakes);
                        tokio::spawn(async move {
                            let outcome = wakes.sender.send(device_id.clone(), event_id).await;
                            wakes.finish_send(&device_id, outcome, Instant::now());
                        });
                    }
                }
            }
        }
    });
}

fn next_event_id() -> String {
    let mut bytes = [0_u8; 16];
    if getrandom::fill(&mut bytes).is_ok() {
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        return format!("reconcile.{hex}");
    }
    static FALLBACK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = FALLBACK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("reconcile.f{n}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_team::host::{Newest, Recent};
    use dure_team::id::{OrgId, ResourceId};

    struct ScriptedSender {
        outcomes: Mutex<VecDeque<WakeOutcome>>,
        sent: Mutex<Vec<(String, String)>>,
    }

    impl ScriptedSender {
        fn new(outcomes: impl IntoIterator<Item = WakeOutcome>) -> Arc<Self> {
            Arc::new(Self {
                outcomes: Mutex::new(outcomes.into_iter().collect()),
                sent: Mutex::default(),
            })
        }

        fn take(&self) -> Vec<(String, String)> {
            std::mem::take(&mut *self.sent.lock().unwrap())
        }
    }

    impl WakeSender for ScriptedSender {
        fn send(
            &self,
            device_id: String,
            event_id: String,
        ) -> Pin<Box<dyn Future<Output = WakeOutcome> + Send>> {
            self.sent.lock().unwrap().push((device_id, event_id));
            let outcome = self
                .outcomes
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(WakeOutcome::Sent);
            Box::pin(async move { outcome })
        }
    }

    fn test_wakes(sender: Arc<ScriptedSender>) -> Arc<ReconcileWakes> {
        let wakes = Arc::new(ReconcileWakes {
            config: Config::default(),
            state: Mutex::default(),
            changed: Arc::new(Notify::new()),
            sender,
            hub_sender: None,
        });
        spawn_scheduler(&wakes);
        wakes
    }

    async fn step(duration: Duration) {
        tokio::time::advance(duration).await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    fn answer(agent: &str, epoch: &str, turns: u64) -> OpenAlert {
        OpenAlert::Answer {
            agent_id: agent.into(),
            terminal_epoch: epoch.into(),
            turns,
        }
    }

    fn dm_page(rows: Vec<(&str, u64, u64, u64, usize)>, has_next: bool) -> RecentPage {
        RecentPage {
            organization_id: OrgId::new("org-1").unwrap(),
            kinds: vec![ConversationKind::Dm],
            items: rows
                .into_iter()
                .map(|(conv, newest, last_read, unread, asking)| Recent {
                    conversation: ResourceId::new(conv).unwrap(),
                    kind: ConversationKind::Dm,
                    with: Vec::new(),
                    newest: Some(Newest {
                        seq: newest,
                        at_ms: 1,
                        author: dure_team::id::PrincipalId::new("p-1").unwrap(),
                        text: "hi".into(),
                        files: 0,
                    }),
                    messages_withdrawn: false,
                    messages_received: false,
                    messages_unconfirmed: false,
                    unread,
                    asking,
                    last_read_seq: last_read,
                })
                .collect(),
            next: has_next.then(|| dure_team::host::RecentCursor {
                at_ms: 1,
                conversation: ResourceId::new("conv-next").unwrap(),
            }),
        }
    }

    fn obs(key: &str) -> AgentObservation<'_> {
        AgentObservation {
            key,
            is_chat: false,
            interaction_session_id: None,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Working,
            attention: AgentRuntimeAttention::None,
            signed_out: false,
            background_work: false,
            terminal_epoch: "ep-1",
            attention_id: None,
            at_limit: false,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn debounce_coalesces_bursts_capped_at_60s_and_spaces_wakes_by_30_minutes() {
        let sender = ScriptedSender::new([WakeOutcome::Sent, WakeOutcome::Sent]);
        let wakes = test_wakes(Arc::clone(&sender));

        for i in 1..=5 {
            wakes.record_delivered(answer(&format!("a-{i}"), "ep-1", 1), &["p1".into()]);
        }

        wakes.observe_agent_read("a-1", "ep-1", 1, None);
        step(Duration::from_secs(15)).await;
        assert!(sender.take().is_empty());

        wakes.observe_agent_read("a-2", "ep-1", 1, None);
        step(Duration::from_secs(15)).await; // t=30s
        assert!(sender.take().is_empty());

        wakes.observe_agent_read("a-3", "ep-1", 1, None);
        step(Duration::from_secs(15)).await; // t=45s
        wakes.observe_agent_read("a-4", "ep-1", 1, None);
        step(Duration::from_secs(14)).await; // t=59s
        assert!(sender.take().is_empty());

        step(Duration::from_secs(1)).await; // t=60s -> fires!
        let first = sender.take();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].0, "p1");
        assert!(first[0].1.starts_with("reconcile."));

        // Another settlement 5 minutes later waits until 30 minutes after the first wake.
        step(Duration::from_secs(5 * 60)).await;
        wakes.observe_agent_read("a-5", "ep-1", 1, None);
        step(Duration::from_secs(24 * 60 + 59)).await;
        assert!(sender.take().is_empty());
        step(Duration::from_secs(1)).await;
        let second = sender.take();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].0, "p1");
        assert_ne!(first[0].1, second[0].1);

        wakes.close();
    }

    #[tokio::test(start_paused = true)]
    async fn only_catalog_read_cancels_planned_wake_never_new_alert_delivery() {
        let sender = ScriptedSender::new([WakeOutcome::Sent, WakeOutcome::Sent]);
        let wakes = test_wakes(Arc::clone(&sender));

        wakes.record_delivered(answer("a-1", "ep-1", 1), &["p1".into()]);
        wakes.observe_agent_read("a-1", "ep-1", 1, None);
        step(Duration::from_secs(10)).await;

        // Delivering a new alert must not cancel the planned wake.
        wakes.record_delivered(answer("a-2", "ep-1", 1), &["p1".into()]);
        step(Duration::from_secs(10)).await;
        assert_eq!(sender.take().len(), 1);

        // Wait past 30-minute spacing, then settle a-2 and cancel via phone catalog read.
        step(MIN_SPACING).await;
        wakes.observe_agent_read("a-2", "ep-1", 1, None);
        step(Duration::from_secs(10)).await;
        wakes.phone_read_catalog("p1", std::time::Instant::now());
        step(Duration::from_secs(60)).await;
        assert!(sender.take().is_empty());

        // Catalog read does not forget still-open alerts.
        wakes.record_delivered(answer("a-3", "ep-1", 1), &["p1".into()]);
        wakes.phone_read_catalog("p1", std::time::Instant::now());
        wakes.observe_agent_read("a-3", "ep-1", 1, None);
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        wakes.close();
    }

    #[tokio::test(start_paused = true)]
    async fn older_catalog_answer_keeps_wake_and_personal_wake_outlasts_catalog_read() {
        let sender = ScriptedSender::new([WakeOutcome::Sent; 4]);
        let wakes = test_wakes(Arc::clone(&sender));

        // 1. Catalog read started BEFORE an agent settlement must not cancel its wake.
        wakes.record_delivered(answer("a-1", "ep-1", 1), &["p1".into()]);
        let older_catalog_ask = std::time::Instant::now()
            .checked_sub(Duration::from_secs(5))
            .unwrap_or_else(std::time::Instant::now);
        std::thread::sleep(Duration::from_millis(2));
        wakes.observe_agent_read("a-1", "ep-1", 1, None);
        step(Duration::from_secs(10)).await;
        wakes.phone_read_catalog("p1", older_catalog_ask);
        step(Duration::from_secs(10)).await;
        assert_eq!(sender.take().len(), 1);

        // 2. Personal message wake survives a fresh catalog read, survives a stale
        //    personal read started before settlement, and cancels on a fresh personal read.
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::Kept {
                conversation: "c-1".into(),
                seq: 2,
            },
            &["p1".into()],
        );
        let older_personal_ask = std::time::Instant::now()
            .checked_sub(Duration::from_secs(5))
            .unwrap_or_else(std::time::Instant::now);
        std::thread::sleep(Duration::from_millis(2));
        wakes.observe_personal_recent(
            &dm_page(vec![("c-1", 2, 2, 0, 0)], false),
            None,
            Some("c-1"),
        );
        step(Duration::from_secs(5)).await;

        // Fresh catalog read does not carry Work messages, so the wake stays.
        wakes.phone_read_catalog("p1", std::time::Instant::now());
        // Stale personal read started before settlement also keeps the wake.
        wakes.phone_read_personal("p1", older_personal_ask);
        step(Duration::from_secs(15)).await;
        assert_eq!(sender.take().len(), 1);

        // Fresh personal read started after settlement cancels a personal wake.
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::Summary {
                conversation: "c-1".into(),
                seq: 3,
            },
            &["p1".into()],
        );
        wakes.observe_personal_recent(
            &dm_page(vec![("c-1", 3, 3, 0, 0)], false),
            None,
            Some("c-1"),
        );
        step(Duration::from_secs(5)).await;
        wakes.phone_read_catalog("p1", std::time::Instant::now());
        wakes.phone_read_personal("p1", std::time::Instant::now());
        step(Duration::from_secs(60)).await;
        assert!(sender.take().is_empty());

        // 3. Mixed wake (catalog + personal): catalog read alone keeps the wake,
        //    then personal read cancels it.
        wakes.record_delivered(answer("a-2", "ep-1", 1), &["p1".into()]);
        wakes.record_delivered(
            OpenAlert::Kept {
                conversation: "c-2".into(),
                seq: 1,
            },
            &["p1".into()],
        );
        wakes.observe_agent_read("a-2", "ep-1", 1, None);
        wakes.observe_personal_recent(
            &dm_page(vec![("c-2", 1, 1, 0, 0)], false),
            None,
            Some("c-2"),
        );
        step(Duration::from_secs(5)).await;
        wakes.phone_read_catalog("p1", std::time::Instant::now());
        step(Duration::from_secs(15)).await;
        assert_eq!(sender.take().len(), 1);

        wakes.close();
    }

    #[tokio::test(start_paused = true)]
    async fn honors_and_clamps_retry_after_on_429_without_retrying_on_its_own() {
        let sender = ScriptedSender::new([
            WakeOutcome::RateLimited(Some(Duration::from_secs(3600))),
            WakeOutcome::Refused,
        ]);
        let wakes = test_wakes(Arc::clone(&sender));

        wakes.record_delivered(answer("a-1", "ep-1", 1), &["p1".into()]);
        wakes.record_delivered(answer("a-2", "ep-1", 1), &["p1".into()]);

        wakes.observe_agent_read("a-1", "ep-1", 1, None);
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        // No automatic retry even after 2 hours with no further settlements.
        step(Duration::from_secs(2 * 3600)).await;
        assert!(sender.take().is_empty());

        // Next settlement plans a wake; Refused still produces no auto-retry.
        wakes.observe_agent_read("a-2", "ep-1", 1, None);
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);
        step(Duration::from_secs(3600)).await;
        assert!(sender.take().is_empty());

        // Huge Retry-After (u64::MAX secs) never panics and is clamped to MAX_RETRY_AFTER (24h).
        let sender2 = ScriptedSender::new([
            WakeOutcome::RateLimited(Some(Duration::from_secs(u64::MAX))),
            WakeOutcome::Sent,
        ]);
        let wakes2 = test_wakes(Arc::clone(&sender2));
        wakes2.record_delivered(answer("b-1", "ep-1", 1), &["p1".into()]);
        wakes2.record_delivered(answer("b-2", "ep-1", 1), &["p1".into()]);
        wakes2.observe_agent_read("b-1", "ep-1", 1, None);
        step(Duration::from_secs(20)).await;
        assert_eq!(sender2.take().len(), 1);

        wakes2.observe_agent_read("b-2", "ep-1", 1, None);
        step(MAX_RETRY_AFTER - Duration::from_secs(1)).await;
        assert!(sender2.take().is_empty());
        step(Duration::from_secs(1)).await;
        assert_eq!(sender2.take().len(), 1);

        wakes.close();
        wakes2.close();
    }

    #[tokio::test(start_paused = true)]
    async fn excludes_acting_phone_even_when_watch_observes_before_answer_returns() {
        let sender = ScriptedSender::new([WakeOutcome::Sent, WakeOutcome::Sent, WakeOutcome::Sent]);
        let wakes = test_wakes(Arc::clone(&sender));
        let both = vec!["p1".to_string(), "p2".to_string()];

        // 1. Read mark from p1 wakes p2 only.
        wakes.record_delivered(answer("a-1", "ep-1", 2), &both);
        wakes.observe_agent_read("a-1", "ep-1", 2, Some("p1"));
        step(Duration::from_secs(20)).await;
        let sent = sender.take();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "p2");

        // 2. Terminal approval answered by p2: watch observes transition BEFORE finish_terminal_answer.
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::TerminalApproval {
                key: "sess-1".into(),
                terminal_epoch: "ep-1".into(),
                attention_id: "att-1".into(),
            },
            &both,
        );
        wakes.begin_terminal_answer("p2", "sess-1", "att-1", true);
        // Concurrent watch pass sees working state before p2's request finishes!
        wakes.observe_agent(&obs("sess-1"));
        wakes.finish_terminal_answer("p2", "sess-1", "att-1", true, true);
        step(Duration::from_secs(20)).await;
        let sent = sender.take();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "p1");

        // 3. Chat approval answered by p1: refused press lifts suppression so desktop settle wakes p1.
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::ChatApproval {
                key: "chat-1".into(),
                interaction_session_id: "int-1".into(),
                request_id: "req-1".into(),
            },
            &["p1".into()],
        );
        wakes.begin_chat_answer("p1", "chat-1", "req-1");
        wakes.finish_chat_answer("p1", "chat-1", "req-1", false);
        wakes.observe_agent(&AgentObservation {
            is_chat: true,
            interaction_session_id: Some("int-1"),
            terminal_epoch: "int-1:tl-1",
            ..obs("chat-1")
        });
        step(Duration::from_secs(20)).await;
        let sent = sender.take();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "p1");

        wakes.close();
    }

    #[tokio::test(start_paused = true)]
    async fn personal_kept_waits_for_question_summary_waits_for_all_dms_and_unrelated_dm_wakes_acting_phone()
     {
        let sender = ScriptedSender::new([WakeOutcome::Sent, WakeOutcome::Sent, WakeOutcome::Sent]);
        let wakes = test_wakes(Arc::clone(&sender));

        wakes.record_delivered(
            OpenAlert::Kept {
                conversation: "c-1".into(),
                seq: 3,
            },
            &["p1".into()],
        );
        // Read through 3, but asking=1 -> still open, no wake.
        wakes.observe_personal_recent(
            &dm_page(vec![("c-1", 3, 3, 0, 1)], false),
            None,
            Some("c-1"),
        );
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        // Question answered (asking=0) -> wakes.
        wakes.observe_personal_recent(
            &dm_page(vec![("c-1", 4, 4, 0, 0)], false),
            None,
            Some("c-1"),
        );
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        // Acting phone reads c-1, while unrelated c-2 also settled -> p1 still wakes for c-2!
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::Kept {
                conversation: "c-1".into(),
                seq: 5,
            },
            &["p1".into()],
        );
        wakes.record_delivered(
            OpenAlert::Kept {
                conversation: "c-2".into(),
                seq: 2,
            },
            &["p1".into()],
        );
        wakes.observe_personal_recent(
            &dm_page(vec![("c-1", 5, 5, 0, 0), ("c-2", 2, 2, 0, 0)], false),
            Some("p1"),
            Some("c-1"),
        );
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        // Summary waits until complete page has zero unread and zero asking across all DMs.
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::Summary {
                conversation: "c-1".into(),
                seq: 6,
            },
            &["p1".into()],
        );
        wakes.observe_personal_recent(
            &dm_page(vec![("c-1", 6, 6, 0, 0), ("c-2", 3, 2, 1, 0)], false),
            None,
            Some("c-1"),
        );
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        wakes.observe_personal_recent(
            &dm_page(vec![("c-1", 6, 6, 0, 0), ("c-2", 3, 3, 0, 0)], true),
            None,
            Some("c-2"),
        );
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        wakes.observe_personal_recent(
            &dm_page(vec![("c-1", 6, 6, 0, 0), ("c-2", 3, 3, 0, 0)], false),
            None,
            Some("c-2"),
        );
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        wakes.close();
    }

    #[tokio::test(start_paused = true)]
    async fn sign_in_input_background_work_and_missing_attention_id_match_phone_rules() {
        let sender = ScriptedSender::new([WakeOutcome::Sent; 6]);
        let wakes = test_wakes(Arc::clone(&sender));

        // 1. TerminalApproval stays open when observation omits attention_id while still blocked.
        wakes.record_delivered(
            OpenAlert::TerminalApproval {
                key: "sess-a".into(),
                terminal_epoch: "ep-1".into(),
                attention_id: "att-1".into(),
            },
            &["p1".into()],
        );
        wakes.observe_agent(&AgentObservation {
            attention: AgentRuntimeAttention::ApprovalRequired,
            attention_id: None,
            ..obs("sess-a")
        });
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        // 2. WaitKind::SignIn stays open while InputRequired + signed_out, settles when signed_out clears.
        wakes.record_delivered(
            OpenAlert::Wait {
                key: "sess-s".into(),
                kind: WaitKind::SignIn,
                terminal_epoch: Some("ep-1".into()),
                attention_id: Some("login-1".into()),
            },
            &["p1".into()],
        );
        wakes.observe_agent(&AgentObservation {
            attention: AgentRuntimeAttention::InputRequired,
            signed_out: true,
            attention_id: Some("login-1"),
            ..obs("sess-s")
        });
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        // Screen-raised InputOrSignIn stays open while InputRequired + signed_out.
        wakes.record_delivered(
            OpenAlert::Wait {
                key: "sess-s".into(),
                kind: WaitKind::InputOrSignIn,
                terminal_epoch: Some("ep-1".into()),
                attention_id: Some("login-1".into()),
            },
            &["p1".into()],
        );
        wakes.observe_agent(&AgentObservation {
            attention: AgentRuntimeAttention::InputRequired,
            signed_out: true,
            attention_id: Some("login-1"),
            ..obs("sess-s")
        });
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        // Clearing signed_out while still InputRequired settles SignIn but keeps InputOrSignIn.
        wakes.observe_agent(&AgentObservation {
            attention: AgentRuntimeAttention::InputRequired,
            signed_out: false,
            attention_id: Some("login-1"),
            ..obs("sess-s")
        });
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        // InputOrSignIn stays open until InputRequired clears.
        step(MIN_SPACING).await;
        wakes.observe_agent(&AgentObservation {
            attention: AgentRuntimeAttention::InputRequired,
            signed_out: false,
            attention_id: Some("login-1"),
            ..obs("sess-s")
        });
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());
        wakes.observe_agent(&obs("sess-s"));
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        // Watch-raised Input settles if agent is now signed_out (matching phone rules).
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::Wait {
                key: "sess-q".into(),
                kind: WaitKind::Input,
                terminal_epoch: Some("ep-1".into()),
                attention_id: Some("q-1".into()),
            },
            &["p1".into()],
        );
        wakes.observe_agent(&AgentObservation {
            attention: AgentRuntimeAttention::InputRequired,
            signed_out: true,
            attention_id: Some("login-2"),
            ..obs("sess-q")
        });
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        // 3. Limit with waiting=true stays open during background_work, settles only on foreground work.
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::Limit {
                key: "sess-l".into(),
                waiting: true,
            },
            &["p1".into()],
        );
        wakes.observe_agent(&AgentObservation {
            background_work: true,
            ..obs("sess-l")
        });
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        wakes.observe_agent(&obs("sess-l"));
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        // 4. Failure stays open on exit, settles when running without error/limit.
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::Wait {
                key: "sess-f".into(),
                kind: WaitKind::Failure,
                terminal_epoch: Some("ep-1".into()),
                attention_id: Some("err-1".into()),
            },
            &["p1".into()],
        );
        wakes.observe_agent(&AgentObservation {
            lifecycle: AgentRuntimeLifecycle::Exited,
            ..obs("sess-f")
        });
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        wakes.observe_agent(&obs("sess-f"));
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        wakes.close();
    }

    #[test]
    fn parses_episode_ids_including_chat_colon_epochs() {
        assert_eq!(
            parse_episode_ids("hmux:pane-1:epoch-7:attention:q-42", "pane-1"),
            (Some("epoch-7".into()), Some("q-42".into()))
        );
        assert_eq!(
            parse_episode_ids("hmux:agent-9:sess-1:tl-2:attention:req-5", "agent-9"),
            (Some("sess-1:tl-2".into()), Some("req-5".into()))
        );
        assert_eq!(
            parse_episode_ids("hmux:other:epoch:attention:1", "pane-1"),
            (None, None)
        );
    }
}
