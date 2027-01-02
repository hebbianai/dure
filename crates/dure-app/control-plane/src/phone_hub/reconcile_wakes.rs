//! Silent background wakes that tell paired phones to re-check which alerts
//! from this computer still stand (#5689).
//!
//! # Invariants
//!
//! - **Not an alert**: wakes stay out of `AlertOwner::told`, `alerts.json` and
//!   `phone_alert_not_sent`. They carry no retry loop of their own; the next
//!   settled alert plans the next wake.
//! - **One cancellation rule**: a planned wake for a phone is cancelled only
//!   when that phone asks this computer for its catalog (from the app or from
//!   the notification service extension), never when a new alert is sent.
//! - **One spacing**: at most one wake per phone every 30 minutes (matching
//!   the push service's `hubReconciles` refill), honoring `Retry-After` on 429.
//! - **In-memory only**: forgetting open alerts on restart is acceptable; the
//!   phone's own foreground/extension reconciliation (Slice 2) covers reopen.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use dure_phone_hub::alerts::{Alert, AlertWakeObserver, Approval, Occasion};
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::push::{PushService, WakeOutcome, send_reconcile_wake};
use dure_team::conversation::ConversationKind;
use dure_team::host::RecentPage;
use hmux_session_protocol::{
    AgentRuntimeActivity, AgentRuntimeAttention, AgentRuntimeLifecycle,
};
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
/// Bounded open-alert memory per paired phone.
const MAX_OPEN_PER_PHONE: usize = 64;

/// Kind of non-ID'd wait alert recorded for a phone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) enum WaitKind {
    Approval,
    Input,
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
    /// Extracts the trackable matter of an `Alert` raised through
    /// `AlertOwner::raise`, if this computer can observe its settlement.
    pub(crate) fn from_alert(alert: &Alert) -> Option<Self> {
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
                kind: WaitKind::Input,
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
    pub(crate) terminal_epoch: &'a str,
    pub(crate) attention_id: Option<&'a str>,
    pub(crate) at_limit: bool,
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
                    || obs.attention_id != Some(attention_id.as_str())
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
                    || obs.attention_id != Some(request_id.as_str())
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
                            || id_changed
                    }
                    WaitKind::SignIn => {
                        epoch_changed
                            || obs.lifecycle != AgentRuntimeLifecycle::Running
                            || obs.attention != AgentRuntimeAttention::AuthRequired
                    }
                    // Matches phone `is_wait_settled`: an exited agent keeps its failure alert.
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

    fn settled_by_chat_left(&self, agent_id: &str) -> bool {
        match self {
            Self::ChatApproval { key, .. } => key == agent_id,
            Self::Wait { key, kind, .. } => {
                key == agent_id && *kind != WaitKind::Failure
            }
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
        *self
            .registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = registry;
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
    next_allowed_at: Option<Instant>,
}

impl PhoneState {
    fn prune_open(&mut self, now: Instant, ttl: Duration) {
        self.open
            .retain(|(_, recorded)| now.saturating_duration_since(*recorded) < ttl);
    }

    fn record(&mut self, alert: OpenAlert, now: Instant, ttl: Duration, max: usize) {
        self.prune_open(now, ttl);
        if let Some(pos) = self.open.iter().position(|(existing, _)| existing == &alert) {
            self.open.remove(pos);
        }
        self.open.push_back((alert, now));
        while self.open.len() > max {
            self.open.pop_front();
        }
    }

    fn plan_wake(&mut self, now: Instant, config: Config) {
        let floor = self.next_allowed_at.unwrap_or(now);
        match &mut self.pending {
            Some(pending) => {
                let desired = (now + config.debounce)
                    .min(pending.first_settled_at + config.max_coalesce);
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
    changed: Notify,
    sender: Arc<dyn WakeSender>,
    hub_sender: Option<Arc<HubWakeSender>>,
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
            changed: Notify::new(),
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
    /// Never cancels an existing planned wake (`dure lead` point 2).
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
    /// wakes for phones whose open alerts are now settled.
    pub(crate) fn observe_agent(&self, obs: &AgentObservation<'_>) {
        self.settle_where(None, |alert| alert.settled_by_agent(obs));
    }

    /// Observes that a local chat agent left the runtime.
    pub(crate) fn observe_chat_left(&self, agent_id: &str) {
        self.settle_where(None, |alert| alert.settled_by_chat_left(agent_id));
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
        self.settle_where(acting_phone, |alert| {
            alert.settled_by_read(agent_id, terminal_epoch, read_through)
        });
    }

    /// Whether any phone currently holds an open `Kept` alert for
    /// `conversation` or any open `Summary` alert.
    pub(crate) fn has_open_personal_for(&self, conversation: &str) -> bool {
        let now = Instant::now();
        let state = self.state();
        state.phones.values().any(|phone| {
            phone.open.iter().any(|(alert, recorded)| {
                now.saturating_duration_since(*recorded) < self.config.open_ttl
                    && matches!(
                        alert,
                        OpenAlert::Summary { .. }
                            | OpenAlert::Kept {
                                conversation: c,
                                ..
                            } if matches!(alert, OpenAlert::Summary { .. }) || c == conversation
                    )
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
    /// other than `acting_phone` whose personal alerts are now settled.
    pub(crate) fn observe_personal_recent(&self, page: &RecentPage, acting_phone: Option<&str>) {
        self.settle_where(acting_phone, |alert| alert.settled_by_personal(page));
    }

    /// Removes the terminal approval or question alert from the phone that
    /// just answered it (`WrittenToPty`), so the subsequent watch transition
    /// wakes other phones without waking the acting phone.
    pub(crate) fn phone_answered_terminal(
        &self,
        device_id: &str,
        session_id: &str,
        attention_id: &str,
        is_approval: bool,
    ) {
        let mut state = self.state();
        let Some(phone) = state.phones.get_mut(device_id) else {
            return;
        };
        phone.open.retain(|(alert, _)| match alert {
            OpenAlert::TerminalApproval {
                key,
                attention_id: aid,
                ..
            } if is_approval => !(key == session_id && aid == attention_id),
            OpenAlert::Wait {
                key,
                kind,
                attention_id: aid,
                ..
            } => {
                let kind_matches = if is_approval {
                    *kind == WaitKind::Approval
                } else {
                    *kind == WaitKind::Input
                };
                let id_matches = aid.as_deref().is_none_or(|id| id == attention_id);
                !(key == session_id && kind_matches && id_matches)
            }
            _ => true,
        });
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
        acting_phone: Option<&str>,
        mut matches: impl FnMut(&OpenAlert) -> bool,
    ) {
        let now = Instant::now();
        let mut planned = false;
        let mut state = self.state();
        if state.closed {
            return;
        }
        for (device_id, phone) in &mut state.phones {
            phone.prune_open(now, self.config.open_ttl);
            let before = phone.open.len();
            phone.open.retain(|(alert, _)| !matches(alert));
            let settled_any = phone.open.len() < before;
            if settled_any && acting_phone != Some(device_id.as_str()) {
                phone.plan_wake(now, self.config);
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
        let mut due = Vec::new();
        let mut earliest: Option<Instant> = None;
        let in_flight = state.in_flight.clone();
        for (device_id, phone) in &mut state.phones {
            if in_flight.contains(device_id) {
                continue;
            }
            let Some(pending) = phone.pending else {
                continue;
            };
            if pending.due_at <= now {
                // Popped before sending so a failure never loops on its own.
                phone.pending = None;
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
                state.in_flight.insert(device_id.clone());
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
                    let allowed = now + self.config.min_spacing;
                    phone.next_allowed_at = Some(
                        phone
                            .next_allowed_at
                            .map_or(allowed, |prev| prev.max(allowed)),
                    );
                    if let Some(pending) = &mut phone.pending {
                        pending.due_at = pending.due_at.max(allowed);
                    }
                }
                WakeOutcome::RateLimited(retry_after) => {
                    let wait = retry_after
                        .filter(|wait| !wait.is_zero())
                        .unwrap_or(self.config.min_spacing);
                    let allowed = now + wait;
                    phone.next_allowed_at = Some(
                        phone
                            .next_allowed_at
                            .map_or(allowed, |prev| prev.max(allowed)),
                    );
                    if let Some(pending) = &mut phone.pending {
                        pending.due_at = pending.due_at.max(allowed);
                    }
                }
                WakeOutcome::Retired => {
                    phone.open.clear();
                    phone.pending = None;
                }
                WakeOutcome::Skipped | WakeOutcome::Refused => {}
            }
        }
        drop(state);
        self.changed.notify_one();
    }
}

impl AlertWakeObserver for ReconcileWakes {
    /// The one cancellation rule (`dure lead` point 2): once a phone asks this
    /// computer for its catalog (from the app or from the notification service
    /// extension), any planned wake for that phone falls away. Open alerts
    /// stay tracked so later settlements still plan a fresh wake.
    fn phone_read_catalog(&self, device_id: &str) {
        let mut state = self.state();
        if let Some(phone) = state.phones.get_mut(device_id)
            && phone.pending.take().is_some()
        {
            drop(state);
            self.changed.notify_one();
        }
    }

    fn phone_answered_chat(&self, device_id: &str, agent_id: &str, request_id: &str) {
        let mut state = self.state();
        let Some(phone) = state.phones.get_mut(device_id) else {
            return;
        };
        phone.open.retain(|(alert, _)| match alert {
            OpenAlert::ChatApproval {
                key,
                request_id: rid,
                ..
            } => !(key == agent_id && rid == request_id),
            OpenAlert::Wait {
                key,
                kind: WaitKind::Approval | WaitKind::Input,
                attention_id: aid,
                ..
            } => {
                let id_matches = aid.as_deref().is_none_or(|id| id == request_id);
                !(key == agent_id && id_matches)
            }
            _ => true,
        });
    }
}

fn spawn_scheduler(wakes: &Arc<ReconcileWakes>) {
    let weak: Weak<ReconcileWakes> = Arc::downgrade(wakes);
    tokio::spawn(async move {
        loop {
            let Some(wakes) = weak.upgrade() else {
                return;
            };
            let notified = wakes.changed.notified();
            tokio::pin!(notified);
            // Register before inspecting state so no notification is missed.
            notified.as_mut().enable();
            match wakes.next_action(Instant::now()) {
                NextAction::Closed => return,
                NextAction::Idle => {
                    drop(wakes);
                    notified.await;
                }
                NextAction::WaitUntil(deadline) => {
                    drop(wakes);
                    tokio::select! {
                        () = tokio::time::sleep_until(deadline) => {}
                        () = notified => {}
                    }
                }
                NextAction::Send(sends) => {
                    for (device_id, event_id) in sends {
                        let wakes = Arc::clone(&wakes);
                        tokio::spawn(async move {
                            let outcome = wakes
                                .sender
                                .send(device_id.clone(), event_id)
                                .await;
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
            changed: Notify::new(),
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
                        deleted: false,
                        has_attachments: false,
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

    #[tokio::test(start_paused = true)]
    async fn debounce_coalesces_bursts_capped_at_60s_and_spaces_wakes_by_30_minutes() {
        let sender = ScriptedSender::new([WakeOutcome::Sent, WakeOutcome::Sent]);
        let wakes = test_wakes(Arc::clone(&sender));

        for i in 1..=5 {
            wakes.record_delivered(answer(&format!("a-{i}"), "ep-1", 1), &["p1".into()]);
        }

        // First settlement schedules wake at +20s.
        wakes.observe_agent_read("a-1", "ep-1", 1, None);
        step(Duration::from_secs(15)).await;
        assert!(sender.take().is_empty());

        // Second settlement at t=15s pushes due_at to t=35s.
        wakes.observe_agent_read("a-2", "ep-1", 1, None);
        step(Duration::from_secs(15)).await; // t=30s
        assert!(sender.take().is_empty());

        // Third at t=30s pushes to t=50s; fourth at t=45s caps at t=60s.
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

        // Delivering a new alert MUST NOT cancel the planned wake (dure lead point 2).
        wakes.record_delivered(answer("a-2", "ep-1", 1), &["p1".into()]);
        step(Duration::from_secs(10)).await;
        assert_eq!(sender.take().len(), 1);

        // Wait past 30-minute spacing, then settle a-2 and cancel via phone catalog read.
        step(MIN_SPACING).await;
        wakes.observe_agent_read("a-2", "ep-1", 1, None);
        step(Duration::from_secs(10)).await;
        wakes.phone_read_catalog("p1");
        step(Duration::from_secs(60)).await;
        assert!(sender.take().is_empty());

        // Catalog read does NOT forget still-open alerts.
        wakes.record_delivered(answer("a-3", "ep-1", 1), &["p1".into()]);
        wakes.phone_read_catalog("p1");
        wakes.observe_agent_read("a-3", "ep-1", 1, None);
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        wakes.close();
    }

    #[tokio::test(start_paused = true)]
    async fn honors_retry_after_on_429_and_never_retries_on_its_own() {
        let sender = ScriptedSender::new([
            WakeOutcome::RateLimited(Some(Duration::from_secs(3600))),
            WakeOutcome::Refused,
            WakeOutcome::UnsupportedKind,
            WakeOutcome::Sent,
        ]);
        let wakes = test_wakes(Arc::clone(&sender));

        wakes.record_delivered(answer("a-1", "ep-1", 1), &["p1".into()]);
        wakes.record_delivered(answer("a-2", "ep-1", 1), &["p1".into()]);
        wakes.record_delivered(answer("a-3", "ep-1", 1), &["p1".into()]);

        // First wake returns 429 Retry-After: 3600s.
        wakes.observe_agent_read("a-1", "ep-1", 1, None);
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        // No automatic retry even after 2 hours with no further settlements.
        step(Duration::from_secs(2 * 3600)).await;
        assert!(sender.take().is_empty());

        // Next settlement plans a wake; push service returns Refused -> still no auto-retry.
        wakes.observe_agent_read("a-2", "ep-1", 1, None);
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);
        step(Duration::from_secs(3600)).await;
        assert!(sender.take().is_empty());

        // Check retry_after actually delays a subsequent settlement within the 429 window.
        let sender2 = ScriptedSender::new([
            WakeOutcome::RateLimited(Some(Duration::from_secs(3600))),
            WakeOutcome::Sent,
        ]);
        let wakes2 = test_wakes(Arc::clone(&sender2));
        wakes2.record_delivered(answer("b-1", "ep-1", 1), &["p1".into()]);
        wakes2.record_delivered(answer("b-2", "ep-1", 1), &["p1".into()]);
        wakes2.observe_agent_read("b-1", "ep-1", 1, None);
        step(Duration::from_secs(20)).await;
        assert_eq!(sender2.take().len(), 1);

        wakes2.observe_agent_read("b-2", "ep-1", 1, None);
        step(Duration::from_secs(3599)).await;
        assert!(sender2.take().is_empty());
        step(Duration::from_secs(1)).await;
        assert_eq!(sender2.take().len(), 1);

        wakes.close();
        wakes2.close();
    }

    #[tokio::test(start_paused = true)]
    async fn excludes_acting_phone_for_read_personal_and_approval_answers() {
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

        // 2. Terminal approval answered by p2 wakes p1 only once watch sees state change.
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::TerminalApproval {
                key: "sess-1".into(),
                terminal_epoch: "ep-1".into(),
                attention_id: "att-1".into(),
            },
            &both,
        );
        wakes.phone_answered_terminal("p2", "sess-1", "att-1", true);
        wakes.observe_agent(&AgentObservation {
            key: "sess-1",
            is_chat: false,
            interaction_session_id: None,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Working,
            attention: AgentRuntimeAttention::None,
            terminal_epoch: "ep-1",
            attention_id: None,
            at_limit: false,
        });
        step(Duration::from_secs(20)).await;
        let sent = sender.take();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "p1");

        // 3. Chat approval answered by p1 wakes p2 only once watch sees state change.
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::ChatApproval {
                key: "chat-1".into(),
                interaction_session_id: "int-1".into(),
                request_id: "req-1".into(),
            },
            &both,
        );
        wakes.phone_answered_chat("p1", "chat-1", "req-1");
        wakes.observe_agent(&AgentObservation {
            key: "chat-1",
            is_chat: true,
            interaction_session_id: Some("int-1"),
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Working,
            attention: AgentRuntimeAttention::None,
            terminal_epoch: "int-1:tl-1",
            attention_id: None,
            at_limit: false,
        });
        step(Duration::from_secs(20)).await;
        let sent = sender.take();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "p2");

        wakes.close();
    }

    #[tokio::test(start_paused = true)]
    async fn personal_kept_waits_for_open_question_and_summary_waits_for_all_dms() {
        let sender = ScriptedSender::new([WakeOutcome::Sent, WakeOutcome::Sent]);
        let wakes = test_wakes(Arc::clone(&sender));

        wakes.record_delivered(
            OpenAlert::Kept {
                conversation: "c-1".into(),
                seq: 3,
            },
            &["p1".into()],
        );
        // Read through 3, but asking=1 -> still open, no wake!
        wakes.observe_personal_recent(&dm_page(vec![("c-1", 3, 3, 0, 1)], false), None);
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        // Question answered (asking=0) -> wakes!
        wakes.observe_personal_recent(&dm_page(vec![("c-1", 4, 4, 0, 0)], false), None);
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        // Summary waits until complete page has zero unread and zero asking across all DMs.
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::Summary {
                conversation: "c-1".into(),
                seq: 5,
            },
            &["p1".into()],
        );
        // Another DM still unread -> no wake.
        wakes.observe_personal_recent(
            &dm_page(vec![("c-1", 5, 5, 0, 0), ("c-2", 2, 1, 1, 0)], false),
            None,
        );
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        // Incomplete page (has_next=true) -> no wake.
        wakes.observe_personal_recent(
            &dm_page(vec![("c-1", 5, 5, 0, 0), ("c-2", 2, 2, 0, 0)], true),
            None,
        );
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        // Complete page, all settled -> wakes!
        wakes.observe_personal_recent(
            &dm_page(vec![("c-1", 5, 5, 0, 0), ("c-2", 2, 2, 0, 0)], false),
            None,
        );
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        wakes.close();
    }

    #[tokio::test(start_paused = true)]
    async fn failure_alert_stays_open_on_exit_and_limit_respects_waiting_flag() {
        let sender = ScriptedSender::new([WakeOutcome::Sent, WakeOutcome::Sent]);
        let wakes = test_wakes(Arc::clone(&sender));

        wakes.record_delivered(
            OpenAlert::Wait {
                key: "sess-f".into(),
                kind: WaitKind::Failure,
                terminal_epoch: Some("ep-1".into()),
                attention_id: Some("err-1".into()),
            },
            &["p1".into()],
        );
        // Agent exits: failure alert stays on phone -> no wake.
        wakes.observe_agent(&AgentObservation {
            key: "sess-f",
            is_chat: false,
            interaction_session_id: None,
            lifecycle: AgentRuntimeLifecycle::Exited,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::None,
            terminal_epoch: "ep-1",
            attention_id: None,
            at_limit: false,
        });
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        // Agent resumes running without error -> settles failure!
        wakes.observe_agent(&AgentObservation {
            key: "sess-f",
            is_chat: false,
            interaction_session_id: None,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Working,
            attention: AgentRuntimeAttention::None,
            terminal_epoch: "ep-1",
            attention_id: None,
            at_limit: false,
        });
        step(Duration::from_secs(20)).await;
        assert_eq!(sender.take().len(), 1);

        // Limit with waiting=true stays open while resting, settles only when working.
        step(MIN_SPACING).await;
        wakes.record_delivered(
            OpenAlert::Limit {
                key: "sess-l".into(),
                waiting: true,
            },
            &["p1".into()],
        );
        wakes.observe_agent(&AgentObservation {
            key: "sess-l",
            is_chat: false,
            interaction_session_id: None,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Waiting,
            attention: AgentRuntimeAttention::None,
            terminal_epoch: "ep-1",
            attention_id: None,
            at_limit: false,
        });
        step(Duration::from_secs(30)).await;
        assert!(sender.take().is_empty());

        wakes.observe_agent(&AgentObservation {
            key: "sess-l",
            is_chat: false,
            interaction_session_id: None,
            lifecycle: AgentRuntimeLifecycle::Running,
            activity: AgentRuntimeActivity::Working,
            attention: AgentRuntimeAttention::None,
            terminal_epoch: "ep-1",
            attention_id: None,
            at_limit: false,
        });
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
