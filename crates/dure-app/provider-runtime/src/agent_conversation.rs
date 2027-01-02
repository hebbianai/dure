use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use SteerPolicy::{Background, Direct, Drain, Work};
use TurnCommand::{Start, Steer};
use dure_agent_transcripts::handover;
use dure_app::{
    AgentCompletePendingAnswerV1, AgentCompleteTurnEffectV1, AgentHistoryHydrationAuthorityV1,
    AgentHistorySnapshotReceiptV1, AgentHistorySnapshotV1, AgentInputOriginV1,
    AgentInteractionBindingV1, AgentInteractionSessionIdV1, AgentInterruptTurnReceiptV1,
    AgentInterruptTurnRequestV1, AgentPendingAnswerIntentV1, AgentPendingAnswerReceiptV1,
    AgentPendingAnswerStateV1, AgentPendingRequestV1, AgentPendingSnapshotV1,
    AgentProviderCursorV1, AgentProviderEventCommitV1, AgentProviderGapV1,
    AgentProviderRuntimeFenceV1, AgentRuntimeReplacementV1, AgentStartTurnIntentV1,
    AgentTimelineCommitReceiptV1, AgentTimelineCursorV1, AgentTimelineReadDirectionV1,
    AgentTimelineReadRequestV1, AgentTimelineReadV1, AgentTimelineStore, AgentTurnEffectReceiptV1,
    AgentTurnEffectStateV1, DomainStoreErrorV1,
};
use futures_util::FutureExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio::time::{Instant, timeout_at};

mod admission;
mod unanswered;
pub use admission::Admission;
pub use unanswered::{STEER_UNANSWERED, steer_unanswered};
pub mod registry;

const SUBSCRIPTION_CAPACITY: usize = 1024;

/// What the queue has to know of a running provider. It never takes the
/// admission's lock: a start that met a reader there would give up, and
/// nothing would try it again.
pub(crate) fn queue_runtime(provider: &dyn AgentProviderCommands) -> dure_app::AgentQueueRuntimeV1 {
    dure_app::AgentQueueRuntimeV1 {
        steers: provider.steers(),
        quiet: provider
            .admission(None)
            .filter(|admission| admission.delay().is_none())
            .and_then(Admission::quiet),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentProviderCommandErrorV1 {
    pub code: String,
    pub detail: String,
    /// The provider surely has nothing of the message.
    pub never_sent: bool,
}

impl AgentProviderCommandErrorV1 {
    pub fn new(code: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            code: bounded_provider_diagnostic(code.into(), 256),
            detail: bounded_provider_diagnostic(detail.into(), 8192),
            never_sent: false,
        }
    }

    pub fn never_sent(mut self) -> Self {
        self.never_sent = true;
        self
    }

    fn receipt(&self) -> Value {
        json!({ "errorCode": self.code, "errorDetail": self.detail })
    }
}

// Bound provider diagnostics once, before either the response or durable JSON
// receipt consumes them. Even maximally escaped text fits the receipt budget.
fn bounded_provider_diagnostic(mut value: String, max_chars: usize) -> String {
    if let Some((boundary, _)) = value.char_indices().nth(max_chars) {
        value.truncate(boundary);
        value.push('…');
    }
    value
}

impl std::fmt::Display for AgentProviderCommandErrorV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "provider command {}: {}", self.code, self.detail)
    }
}

impl std::error::Error for AgentProviderCommandErrorV1 {}

/// The refusal of a provider without a mid-turn channel.
fn steer_unsupported() -> AgentProviderCommandErrorV1 {
    AgentProviderCommandErrorV1::new(
        "steer_unsupported",
        "this provider cannot accept mid-turn input",
    )
}

/// Who can send again after a refused or unanswered steer (#4301).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SteerPolicy {
    /// Unconfirmed: the store queues no copy and nothing sends it again by
    /// itself. Whoever sent the message is shown that it may not have
    /// arrived, and decides.
    Direct,
    /// Work retries a refusal but leaves uncertainty to the sender.
    Work,
    /// A refusal, so the input is queued again. Nobody would send Dure's
    /// own input again.
    Background,
    /// A drain keeps waiting for its own reply even if the turn ends.
    /// Only a lost reply needs the sender marks from the claim.
    Drain { sent: bool },
}

impl SteerPolicy {
    fn records(self, error: AgentProviderCommandErrorV1) -> AgentProviderCommandErrorV1 {
        if matches!(self, Direct | Work | Drain { sent: true }) && error.code == STEER_UNANSWERED {
            AgentProviderCommandErrorV1::new(
                dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE,
                format!(
                    "{} Check the conversation before sending again.",
                    error.detail
                ),
            )
        } else {
            error
        }
    }
}

pub type AgentProviderCommandFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Value, AgentProviderCommandErrorV1>> + Send + 'a>>;

#[derive(Clone, Copy)]
pub enum ReservedInput {
    Direct,
    Queued,
}

/// An in-memory clock for providers that announce only the edges. A
/// repeated start (or another read of Pi's busy state) keeps the same age.
#[derive(Default)]
pub(crate) struct CompactionClock(std::sync::atomic::AtomicU64);

impl CompactionClock {
    pub(crate) fn observe(&self, compacting: bool) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if !compacting {
            return self.0.swap(0, Relaxed) != 0;
        }
        let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) else {
            return false;
        };
        self.0
            .compare_exchange(0, now.as_millis() as u64, Relaxed, Relaxed)
            .is_ok()
    }

    pub(crate) fn since(&self) -> Option<u64> {
        let since = self.0.load(std::sync::atomic::Ordering::Relaxed);
        (since != 0).then_some(since)
    }
}

#[derive(Clone, Copy)]
enum TurnCommand {
    Start(ReservedInput),
    Steer(SteerPolicy),
}

struct DetachedWait {
    deadline: futures_util::future::Shared<tokio::time::Sleep>,
    turn_end: Option<tokio::sync::watch::Receiver<()>>,
}

/// A live bridge can keep a command running after its caller leaves.
/// The weak reference lives only as long as that exact connection.
#[derive(Default)]
pub struct TurnReplies {
    owner: std::sync::OnceLock<std::sync::Weak<dyn AgentProviderCommands>>,
    pub(crate) refresh: tokio::sync::Notify,
    pub(crate) ended: tokio::sync::watch::Sender<()>,
    starting: tokio::sync::watch::Sender<Option<(dure_app::AgentTimelineActiveTurnV1, Instant)>>,
}

impl TurnReplies {
    pub fn attach(&self, commands: Arc<dyn AgentProviderCommands>) {
        let _ = self.owner.set(Arc::downgrade(&commands));
    }

    pub(crate) fn starting(&self) -> bool {
        self.starting.borrow().is_some()
    }

    /// A person's Stop waits out the start's remaining time. Only a
    /// still-unanswered start on that same turn calls for ending the provider.
    pub(crate) async fn ready(&self, request: &AgentInterruptTurnRequestV1) -> bool {
        let mut start = self.starting.subscribe();
        let Some((id, until)) = start.borrow_and_update().clone() else {
            return true;
        };
        id.turn_id != request.turn_id
            || id.client_message_id != request.client_message_id
            || timeout_at(until, start.changed()).await.is_ok()
    }
}

/// Provider-private command adapter. Event translation travels in the opposite
/// direction through `commit_provider_event`; the common service never branches
/// on provider identity.
pub trait AgentProviderCommands: Send + Sync {
    /// Live activity only. Never creates or completes a timeline turn.
    fn compacting_since_ms(&self) -> Option<u64> {
        None
    }

    fn turn_replies(&self) -> Option<(&TurnReplies, std::time::Duration)> {
        None
    }

    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a>;

    /// Whether the provider's connection can still carry commands. A runtime
    /// whose connection has ended holds queued input for its replacement
    /// instead of claiming and failing it.
    fn connection_open(&self) -> bool {
        true
    }

    /// Read provider state before taking the head of the queue. A failed
    /// read leaves the same input in place for the replacement runtime.
    fn queue_ready<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
    ) -> futures_util::future::BoxFuture<'a, Result<bool, AgentProviderCommandErrorV1>> {
        Box::pin(async { Ok(true) })
    }

    fn start_queued<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        self.start_turn(binding, intent)
    }

    /// A provider that reserves input until it confirms a new turn.
    /// None as the message ID asks about the head of the queue.
    fn admission(&self, _id: Option<&dure_app::AgentClientMessageIdV1>) -> Option<&Admission> {
        None
    }

    /// The reader must wait for the start to commit before appending output.
    fn start_reserved<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
        _source: ReservedInput,
        _committed: tokio::sync::oneshot::Receiver<()>,
    ) -> AgentProviderCommandFuture<'a> {
        self.start_turn(binding, intent)
    }

    fn refusal_rows(
        &self,
        _error: &AgentProviderCommandErrorV1,
    ) -> Vec<dure_app::AgentTimelineItemBodyV1> {
        Vec::new()
    }

    /// For a per-turn client without a persistent session host.
    fn stop_client(&self) -> AgentProviderCommandFuture<'_> {
        Box::pin(async {
            Err(AgentProviderCommandErrorV1::new(
                "stop_client_unsupported",
                "This provider does not run a per-turn client.",
            ))
        })
    }

    /// Whether the provider has a mid-turn channel ([`Self::steer_turn`]).
    /// A steer to one without is refused before anything is recorded, and
    /// clients fall back to queueing.
    fn steers(&self) -> bool {
        false
    }

    /// True only when the attached provider reports no running turn.
    fn attached_idle(&self) -> bool {
        false
    }

    /// A cloud steer enters the provider's own queue. Losing the receipt
    /// cannot tell us whether that input will start another turn.
    fn queues_steers(&self) -> bool {
        false
    }

    /// Delivers one user message into the RUNNING turn, applied by the
    /// provider at its next tool boundary. Only called when [`Self::steers`].
    fn steer_turn<'a>(
        &'a self,
        _binding: &'a AgentInteractionBindingV1,
        _intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async { Err(steer_unsupported()) })
    }

    fn answer_pending<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentPendingAnswerIntentV1,
        request: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a>;

    /// Whether the provider has a Stop at all ([`Self::interrupt_turn`]). One
    /// without refuses each, and its turn stays open to what the person sends
    /// next: a Stop asked of it is not kept (#3633).
    fn stops(&self) -> bool {
        true
    }

    fn interrupt_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a>;
}

#[derive(Debug)]
pub enum AgentConversationErrorV1 {
    Store(DomainStoreErrorV1),
    Provider(AgentProviderCommandErrorV1),
    Clock,
}

impl std::fmt::Display for AgentConversationErrorV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Store(error) => error.fmt(formatter),
            Self::Provider(error) => error.fmt(formatter),
            Self::Clock => formatter.write_str("system clock is before the Unix epoch"),
        }
    }
}

impl std::error::Error for AgentConversationErrorV1 {}

impl From<DomainStoreErrorV1> for AgentConversationErrorV1 {
    fn from(error: DomainStoreErrorV1) -> Self {
        Self::Store(error)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentConversationNotificationKindV1 {
    Timeline,
    LiveText,
    PendingRequests,
    HistoryGap,
    Runtime,
    Goal,
    Recovery,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentConversationNotificationV1 {
    pub interaction_session_id: AgentInteractionSessionIdV1,
    pub timeline_cursor: AgentTimelineCursorV1,
    pub kinds: Vec<AgentConversationNotificationKindV1>,
}

type AcceptedInput = Box<dyn Fn(&dure_app::AgentIdV1) + Send + Sync>;

pub trait CloudMessages: Send + Sync {
    fn accept<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<(), crate::agent_conversation_api::AgentConversationApiErrorV1>,
    >;
    fn outbound<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
        handovers: &'a [String],
    ) -> futures_util::future::BoxFuture<'a, String>;
}

/// Detached provider-neutral conversation authority. Broadcast messages are
/// invalidation hints only; reconnect always fetches the durable store first.
pub struct AgentConversationService<S> {
    pub(crate) cloud_messages: Arc<std::sync::OnceLock<Arc<dyn CloudMessages>>>,
    store: Arc<S>,
    notifications: broadcast::Sender<AgentConversationNotificationV1>,
    /// Carries only non-`LiveText` announcements so state followers (activity
    /// feeds, delivery loops, continuation) cannot be lagged by streaming text
    /// token bursts.
    state_notifications: broadcast::Sender<AgentConversationNotificationV1>,
    backend_home: Option<std::path::PathBuf>,
    // Admission publishes the row before the provider replies. Load depends
    // on the subsequent acceptance, including a steer into a running turn.
    accepted_inputs: Arc<std::sync::OnceLock<AcceptedInput>>,
}

impl<S> Clone for AgentConversationService<S> {
    fn clone(&self) -> Self {
        Self {
            store: self.store.clone(),
            cloud_messages: self.cloud_messages.clone(),
            notifications: self.notifications.clone(),
            state_notifications: self.state_notifications.clone(),
            backend_home: self.backend_home.clone(),
            accepted_inputs: self.accepted_inputs.clone(),
        }
    }
}

impl<S> AgentConversationService<S>
where
    S: AgentTimelineStore + 'static,
{
    pub fn new(store: Arc<S>) -> Self {
        let (notifications, _) = broadcast::channel(SUBSCRIPTION_CAPACITY);
        let (state_notifications, _) = broadcast::channel(SUBSCRIPTION_CAPACITY);
        Self {
            store,
            notifications,
            state_notifications,
            backend_home: None,
            cloud_messages: Default::default(),
            accepted_inputs: Default::default(),
        }
    }

    pub fn install_cloud_messages(&self, check: Arc<dyn CloudMessages>) {
        assert!(self.cloud_messages.set(check).is_ok());
    }

    pub fn with_backend_home(mut self, home: impl Into<std::path::PathBuf>) -> Self {
        self.backend_home = Some(home.into());
        self
    }

    pub(crate) fn backend_home(&self) -> Option<&std::path::Path> {
        self.backend_home.as_deref()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AgentConversationNotificationV1> {
        self.notifications.subscribe()
    }

    /// Subscribes only to announcements that include a non-`LiveText` change.
    pub fn subscribe_state(&self) -> broadcast::Receiver<AgentConversationNotificationV1> {
        self.state_notifications.subscribe()
    }

    /// How many follow the changes.
    #[cfg(any(test, feature = "test-support"))]
    pub fn readers(&self) -> usize {
        self.notifications.receiver_count() + self.state_notifications.receiver_count()
    }

    pub async fn create(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<AgentInteractionBindingV1, AgentConversationErrorV1> {
        Ok(self.store.create_agent_interaction(binding).await?)
    }

    pub(crate) async fn recover_turn_effects(
        &self,
        binding: &AgentInteractionBindingV1,
        queues_steers: bool,
        provider_idle: bool,
    ) -> Result<(), AgentConversationErrorV1> {
        Ok(self
            .store
            .recover_agent_turn_effects_with_idle(binding, now_ms()?, queues_steers, provider_idle)
            .await?)
    }

    pub(crate) async fn has_abandoned_queued_start(
        &self,
        binding: &AgentInteractionBindingV1,
        client_message_id: &dure_app::AgentClientMessageIdV1,
    ) -> Result<bool, AgentConversationErrorV1> {
        Ok(self
            .store
            .has_abandoned_queued_start(binding, client_message_id)
            .await?)
    }

    pub async fn binding(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
    ) -> Result<Option<AgentInteractionBindingV1>, AgentConversationErrorV1> {
        Ok(self.store.agent_interaction(interaction_session_id).await?)
    }

    pub async fn binding_for_agent(
        &self,
        agent_id: &dure_app::AgentIdV1,
    ) -> Result<Option<AgentInteractionBindingV1>, AgentConversationErrorV1> {
        Ok(self.store.agent_interaction_for_agent(agent_id).await?)
    }

    pub async fn replace_runtime(
        &self,
        replacement: &AgentRuntimeReplacementV1,
    ) -> Result<AgentInteractionBindingV1, AgentConversationErrorV1> {
        let binding = self
            .store
            .replace_agent_interaction_runtime(replacement)
            .await?;
        let read = self
            .store
            .read_agent_timeline(&AgentTimelineReadRequestV1 {
                schema_version: replacement.schema_version,
                interaction_session_id: replacement.interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 1,
            })
            .await?;
        let cursor = match read {
            AgentTimelineReadV1::Page { page } => page.final_cursor,
            AgentTimelineReadV1::Reset { .. } => {
                return Err(DomainStoreErrorV1::IdentityConflict {
                    entity: "agent_interaction_runtime",
                    id: replacement.interaction_session_id.to_string(),
                    reason: "runtime replacement did not converge to the current timeline".into(),
                }
                .into());
            }
        };
        self.publish_after_commit(
            replacement.interaction_session_id.clone(),
            cursor,
            vec![
                AgentConversationNotificationKindV1::Timeline,
                AgentConversationNotificationKindV1::LiveText,
                AgentConversationNotificationKindV1::PendingRequests,
            ],
        );
        Ok(binding)
    }

    pub async fn read(
        &self,
        request: &AgentTimelineReadRequestV1,
    ) -> Result<AgentTimelineReadV1, AgentConversationErrorV1> {
        Ok(self.store.read_agent_timeline(request).await?)
    }

    /// [`Self::read`] for a client, which shows the conversation to a
    /// person: a message its sender deleted reads as that, without its
    /// words (#5097).
    pub async fn read_shown(
        &self,
        request: &AgentTimelineReadRequestV1,
    ) -> Result<AgentTimelineReadV1, AgentConversationErrorV1> {
        Ok(self.store.read_agent_timeline_shown(request).await?)
    }

    pub async fn provider_cursor(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        runtime: &AgentProviderRuntimeFenceV1,
    ) -> Result<AgentProviderCursorV1, AgentConversationErrorV1> {
        Ok(self
            .store
            .agent_provider_cursor(interaction_session_id, runtime)
            .await?)
    }

    /// End a session on the exact runtime the backend knows stopped. As
    /// with a bridge's exit, queued messages wait for the next session.
    pub async fn record_session_ended(
        &self,
        session: &AgentInteractionSessionIdV1,
        runtime: &AgentProviderRuntimeFenceV1,
        reason: &str,
    ) -> Result<(), AgentConversationErrorV1> {
        use dure_app::{
            AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentProviderEventIdentityV1,
            AgentTimelineItemBodyV1, AgentTimelineItemDraftV1, AgentTimelineItemIdV1,
            AgentTimelineLifecycleStateV1, AgentTimelineMutationV1,
        };
        use sha2::{Digest, Sha256};

        let cursor = self.provider_cursor(session, runtime).await?;
        let sequence = cursor.committed_through_sequence + 1;
        let at = now_ms()?;
        let item_id = AgentTimelineItemIdV1::new(format!(
            "session-exited-{:x}-{sequence}",
            Sha256::digest(runtime.runtime_generation.as_bytes())
        ))
        .map_err(|error| DomainStoreErrorV1::InvalidRecord {
            field: "itemId",
            reason: error.to_string(),
        })?;
        self.commit_provider_event(&AgentProviderEventCommitV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: session.clone(),
            event: AgentProviderEventIdentityV1 {
                runtime: runtime.clone(),
                sequence,
            },
            source_fingerprint: format!("session-exited-{:x}", Sha256::digest(reason.as_bytes())),
            mutations: vec![AgentTimelineMutationV1::Append {
                item: AgentTimelineItemDraftV1 {
                    item_id,
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::SessionExited,
                        detail: Some(json!({ "reason": reason }).to_string()),
                    },
                    created_at_ms: at,
                },
            }],
            recorded_at_ms: at,
        })
        .await?;
        Ok(())
    }

    pub async fn commit_provider_event(
        &self,
        event: &AgentProviderEventCommitV1,
    ) -> Result<AgentTimelineCommitReceiptV1, AgentConversationErrorV1> {
        let mut settled: Option<dure_app::AgentHistorySettled> = None;
        if matches!(
            event.mutations.as_slice(),
            [dure_app::AgentTimelineMutationV1::SettleHistory { .. }]
        ) {
            let service = self.clone();
            let id = event.interaction_session_id.clone();
            settled = Some(Box::new(move |cursor| {
                service.publish_after_commit(
                    id,
                    cursor,
                    vec![AgentConversationNotificationKindV1::Timeline],
                );
            }));
        }
        let receipt = self
            .store
            .apply_agent_provider_event_observed(event, settled)
            .await?;
        let mut kinds = Vec::new();
        if receipt.timeline_changed {
            kinds.push(AgentConversationNotificationKindV1::Timeline);
            if event
                .mutations
                .iter()
                .any(|m| matches!(m, dure_app::AgentTimelineMutationV1::AcceptInput { .. }))
                && let Some(listener) = self.accepted_inputs.get()
                && let Ok(Some(binding)) = self
                    .store
                    .agent_interaction(&event.interaction_session_id)
                    .await
            {
                listener(&binding.agent_id);
            }
        }
        if receipt.live_text_changed {
            kinds.push(AgentConversationNotificationKindV1::LiveText);
        }
        if receipt.pending_changed {
            kinds.push(AgentConversationNotificationKindV1::PendingRequests);
        }
        self.publish_after_commit(
            event.interaction_session_id.clone(),
            receipt.timeline_cursor.clone(),
            kinds,
        );
        Ok(receipt)
    }

    pub async fn record_provider_gap(
        &self,
        gap: &AgentProviderGapV1,
    ) -> Result<AgentTimelineCommitReceiptV1, AgentConversationErrorV1> {
        let receipt = self.store.record_agent_provider_gap(gap).await?;
        if !receipt.duplicate {
            self.publish_after_commit(
                gap.interaction_session_id.clone(),
                receipt.timeline_cursor.clone(),
                vec![
                    AgentConversationNotificationKindV1::HistoryGap,
                    AgentConversationNotificationKindV1::Timeline,
                ],
            );
        }
        Ok(receipt)
    }

    pub async fn backfill_assistant_message(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        timeline_epoch: &dure_app::AgentTimelineEpochV1,
        item_id: &dure_app::AgentTimelineItemIdV1,
        markdown: &str,
    ) -> Result<bool, AgentConversationErrorV1> {
        let Some(cursor) = self
            .store
            .backfill_agent_timeline_assistant_message(
                interaction_session_id,
                timeline_epoch,
                item_id,
                markdown,
            )
            .await?
        else {
            return Ok(false);
        };
        self.publish_after_commit(
            interaction_session_id.clone(),
            cursor,
            vec![AgentConversationNotificationKindV1::Timeline],
        );
        Ok(true)
    }

    pub async fn reconcile_history(
        &self,
        snapshot: &AgentHistorySnapshotV1,
    ) -> Result<AgentHistorySnapshotReceiptV1, AgentConversationErrorV1> {
        let receipt = self.store.reconcile_agent_history(snapshot).await?;
        self.publish_history(snapshot, &receipt);
        Ok(receipt)
    }

    /// Continues a timeline that already holds part of the conversation with
    /// the provider history recorded after it (see
    /// [`AgentTimelineStore::continue_agent_history`]).
    pub async fn continue_history(
        &self,
        snapshot: &AgentHistorySnapshotV1,
    ) -> Result<AgentHistorySnapshotReceiptV1, AgentConversationErrorV1> {
        let receipt = self.store.continue_agent_history(snapshot).await?;
        self.publish_history(snapshot, &receipt);
        Ok(receipt)
    }

    fn publish_history(
        &self,
        snapshot: &AgentHistorySnapshotV1,
        receipt: &AgentHistorySnapshotReceiptV1,
    ) {
        // A windowed or continued history adds rows without completing; open
        // views still need to read them.
        if receipt.newly_completed || receipt.timeline_changed {
            self.publish_after_commit(
                snapshot.binding.interaction_session_id.clone(),
                receipt.timeline_cursor.clone(),
                vec![AgentConversationNotificationKindV1::Timeline],
            );
        }
    }

    pub async fn history_hydration_authority(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
    ) -> Result<AgentHistoryHydrationAuthorityV1, AgentConversationErrorV1> {
        self.store
            .agent_history_hydration_authority(interaction_session_id)
            .await
            .map_err(Into::into)
    }

    pub async fn reconcile_pending_snapshot(
        &self,
        snapshot: &AgentPendingSnapshotV1,
    ) -> Result<AgentTimelineCommitReceiptV1, AgentConversationErrorV1> {
        let receipt = self
            .store
            .reconcile_agent_pending_snapshot(snapshot)
            .await?;
        if receipt.pending_changed {
            self.publish_after_commit(
                snapshot.interaction_session_id.clone(),
                receipt.timeline_cursor.clone(),
                vec![AgentConversationNotificationKindV1::PendingRequests],
            );
        }
        Ok(receipt)
    }

    pub async fn invalidate_runtime(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<(), AgentConversationErrorV1> {
        let read = self
            .store
            .read_agent_timeline(&AgentTimelineReadRequestV1 {
                schema_version: dure_app::AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: binding.interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 1,
            })
            .await?;
        let AgentTimelineReadV1::Page { page } = read else {
            return Err(DomainStoreErrorV1::IdentityConflict {
                entity: "agent_interaction_runtime",
                id: binding.interaction_session_id.to_string(),
                reason: "runtime invalidation did not resolve the current timeline".into(),
            }
            .into());
        };
        if !page.binding.same_runtime_authority(binding) {
            return Ok(());
        }
        self.publish_after_commit(
            binding.interaction_session_id.clone(),
            page.final_cursor,
            vec![AgentConversationNotificationKindV1::Runtime],
        );
        Ok(())
    }

    /// Starts a turn with `intent`, which came on the route `origin` names.
    pub async fn start_turn<P>(
        &self,
        provider: &P,
        intent: &AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
    ) -> Result<AgentTurnEffectReceiptV1, AgentConversationErrorV1>
    where
        P: AgentProviderCommands + ?Sized,
    {
        let admission = provider.admission(Some(&intent.client_message_id));
        // An acknowledgment wait must never hold another sender. As for
        // an active turn in the store, deliver_input can queue immediately.
        let _guard = admission
            .map(|a| a.serial.try_lock())
            .transpose()
            .map_err(|_| DomainStoreErrorV1::IdentityConflict {
                entity: "agent_turn",
                id: intent.turn_id.to_string(),
                reason: "another turn is already being admitted".into(),
            })?;
        let prepared = self.store.record_agent_turn_intent(intent, origin).await?;
        self.execute_turn(provider, prepared, admission, Start(ReservedInput::Direct))
            .await
    }

    pub async fn continue_turn<P>(
        &self,
        provider: &P,
        request: &dure_app::AgentContinueTurnRequestV1,
    ) -> Result<Option<AgentTurnEffectReceiptV1>, AgentConversationErrorV1>
    where
        P: AgentProviderCommands + ?Sized,
    {
        let Ok(_guard) = provider
            .admission(None)
            .map(|a| a.serial.try_lock())
            .transpose()
        else {
            return Ok(None);
        };
        let Some(prepared) = self.store.prepare_agent_continuation_turn(request).await? else {
            return Ok(None);
        };
        self.execute_turn(provider, prepared, None, Start(ReservedInput::Direct))
            .await
            .map(Some)
    }

    /// Queues `intent`, which came by `route`.
    pub async fn enqueue_turn(
        &self,
        intent: &AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
        route: dure_app::AgentQueuedInputRouteV1<'_>,
    ) -> Result<dure_app::AgentQueuedTurnRecordV1, AgentConversationErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        let receipt = self.store.queue_agent_input(intent, origin, route).await?;
        self.publish_after_commit(
            intent.interaction_session_id.clone(),
            receipt.timeline_cursor.clone(),
            vec![AgentConversationNotificationKindV1::Timeline],
        );
        Ok(receipt)
    }

    pub(crate) async fn inspect_input(
        &self,
        request: &dure_app::AgentInputReadRequestV1,
        runtime: Option<&dure_app::AgentQueueRuntimeRead<'_>>,
    ) -> Result<dure_app::AgentInputInspectionV1, AgentConversationErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        Ok(self
            .store
            .inspect_agent_input_with_wait(
                &request.interaction_session_id,
                &request.client_message_id,
                runtime,
            )
            .await?)
    }

    pub async fn read_queue(
        &self,
        request: &dure_app::AgentQueueReadRequestV1,
    ) -> Result<dure_app::AgentQueuedInputPageV1, AgentConversationErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        Ok(self
            .store
            .read_queued_agent_turns(&request.interaction_session_id, request.after_sequence)
            .await?)
    }

    pub(crate) async fn cancel_queued_turn(
        &self,
        request: &dure_app::AgentCancelQueuedTurnV1,
        awaiting: &(dyn Fn(&AgentInteractionBindingV1) -> bool + Sync),
    ) -> Result<dure_app::AgentQueuedTurnRecordV1, AgentConversationErrorV1>
    where
        S: dure_app::AgentQueuedTurnStore,
    {
        let receipt = self
            .store
            .cancel_queued_agent_turn_unless(request, now_ms()?, awaiting)
            .await?;
        self.publish_after_commit(
            request.interaction_session_id.clone(),
            receipt.timeline_cursor.clone(),
            vec![AgentConversationNotificationKindV1::Timeline],
        );
        Ok(receipt)
    }

    /// Tells the conversation's readers of a change that no write of the
    /// conversation's own announced: Dure's notice that waits says something
    /// new, without a row, or a row says that a message was deleted. A reader
    /// that misses it reads both when anything else changes.
    pub(crate) async fn announce_queue_change(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
    ) {
        if let Ok(AgentTimelineReadV1::Page { page }) = self
            .read(&AgentTimelineReadRequestV1 {
                schema_version: 1,
                interaction_session_id: interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 1,
            })
            .await
        {
            self.publish_after_commit(
                interaction_session_id.clone(),
                page.final_cursor,
                vec![AgentConversationNotificationKindV1::Timeline],
            );
        }
    }

    pub(crate) async fn start_queued_turn<P>(
        &self,
        provider: &P,
        binding: &AgentInteractionBindingV1,
    ) -> Result<Option<AgentTurnEffectReceiptV1>, AgentConversationErrorV1>
    where
        P: AgentProviderCommands + ?Sized,
        S: dure_app::AgentQueuedTurnStore,
    {
        if !provider.connection_open() {
            return Err(DomainStoreErrorV1::Unavailable {
                entity: "agent_interaction_runtime",
                id: binding.interaction_session_id.to_string(),
                reason: "provider connection has ended".into(),
            }
            .into());
        }
        if provider.steers()
            && let Some(steer) = self
                .store
                .claim_queued_agent_steer(
                    &binding.interaction_session_id,
                    &binding.runtime,
                    now_ms()?,
                )
                .await?
        {
            // Its sender was answered when it was queued, so nobody waits
            // for this steer. What someone sent is unconfirmed all the same:
            // its provider may have taken it and is not given it twice, and
            // the store says so under the message (#4301).
            let policy = Drain { sent: steer.sent };
            return self
                .execute_turn(provider, steer.effect, None, Steer(policy))
                .await
                .map(Some);
        }
        let admission = provider.admission(None);
        let Ok(_guard) = admission.map(|a| a.serial.try_lock()).transpose() else {
            // Completion publishes a timeline notification.
            return Ok(None);
        };
        if admission.is_some_and(|a| a.delay().is_some()) {
            return Ok(None);
        }
        if !provider.queue_ready(binding).await? {
            if !provider.connection_open() {
                return Err(DomainStoreErrorV1::Unavailable {
                    entity: "agent_interaction_runtime",
                    id: binding.interaction_session_id.to_string(),
                    reason: "provider connection has ended".into(),
                }
                .into());
            }
            return Ok(None);
        }
        while self
            .store
            .take_resting_handover(&binding.interaction_session_id, &binding.runtime, now_ms()?)
            .await?
        {
            self.announce_queue_change(&binding.interaction_session_id)
                .await;
        }
        let quiet = admission.and_then(Admission::quiet);
        let Some(prepared) = self
            .store
            .prepare_queued_agent_turn_with_admission(
                &binding.interaction_session_id,
                &binding.runtime,
                now_ms()?,
                admission.is_some(),
                quiet.as_ref(),
            )
            .await?
        else {
            // The queue can have settled its last unanswered reservation
            // without starting a turn to publish the timeline change.
            if admission.is_some()
                && !self
                    .store
                    .has_queued_agent_turns(&binding.interaction_session_id)
                    .await?
            {
                self.announce_queue_change(&binding.interaction_session_id)
                    .await;
            }
            return Ok(None);
        };
        match self
            .execute_turn(provider, prepared, admission, Start(ReservedInput::Queued))
            .await
        {
            Err(AgentConversationErrorV1::Provider(error))
                if quiet.is_some()
                    || (admission.is_some() && error.code == "cloud_thread_busy") =>
            {
                Ok(None)
            }
            result => result.map(Some),
        }
    }

    pub(crate) async fn start_goal_turn<P>(
        &self,
        provider: &P,
        request: &dure_app::AgentGoalTurnRequestV1,
    ) -> Result<Option<AgentTurnEffectReceiptV1>, AgentConversationErrorV1>
    where
        P: AgentProviderCommands + ?Sized,
        S: dure_app::AgentGoalStore,
    {
        let Ok(_guard) = provider
            .admission(None)
            .map(|a| a.serial.try_lock())
            .transpose()
        else {
            return Ok(None);
        };
        let Some(prepared) = self.store.prepare_agent_goal_turn(request).await? else {
            self.publish_goal_change(&request.agent_id).await?;
            return Ok(None);
        };
        self.execute_turn(provider, prepared, None, Start(ReservedInput::Direct))
            .await
            .map(Some)
    }

    pub(crate) async fn start_recovery_turn<P>(
        &self,
        provider: &P,
        attempt_id: &str,
        policy_override: Option<&dure_app::ProviderRecoveryPolicyV1>,
    ) -> Result<Option<AgentTurnEffectReceiptV1>, AgentConversationErrorV1>
    where
        P: AgentProviderCommands + ?Sized,
        S: dure_app::AgentRecoveryStore,
    {
        let Ok(_guard) = provider
            .admission(None)
            .map(|a| a.serial.try_lock())
            .transpose()
        else {
            return Ok(None);
        };
        let Some(prepared) = self
            .store
            .prepare_agent_recovery_turn_with_policy(attempt_id, now_ms()?, policy_override)
            .await?
        else {
            return Ok(None);
        };
        self.execute_turn(provider, prepared, None, Start(ReservedInput::Direct))
            .await
            .map(Some)
    }

    async fn execute_turn<P: AgentProviderCommands + ?Sized>(
        &self,
        provider: &P,
        mut prepared: AgentTurnEffectReceiptV1,
        admission: Option<&Admission>,
        command: TurnCommand,
    ) -> Result<AgentTurnEffectReceiptV1, AgentConversationErrorV1> {
        if !prepared.newly_prepared {
            return Ok(prepared);
        }
        let intent = &prepared.intent;
        let binding = self
            .exact_binding(&intent.interaction_session_id, &intent.runtime)
            .await?;
        if admission.and_then(Admission::quiet).is_none() {
            self.publish_after_commit(
                intent.interaction_session_id.clone(),
                prepared.timeline_cursor.clone(),
                vec![AgentConversationNotificationKindV1::Timeline],
            );
        }
        if let Some((replies, wait)) = provider.turn_replies()
            && let Some(owner) = replies.owner.get().and_then(std::sync::Weak::upgrade)
        {
            let until = Instant::now() + wait;
            let service = self.clone();
            let input = intent.clone();
            if matches!(command, Start(_)) {
                replies.starting.send_replace(Some((
                    dure_app::AgentTimelineActiveTurnV1 {
                        turn_id: input.turn_id.clone(),
                        client_message_id: input.client_message_id.clone(),
                    },
                    until,
                )));
            }
            // Direct background input waits for both the caller's deadline
            // and the turn's end, in either order, even if the caller leaves.
            let deadline = tokio::time::sleep_until(until).shared();
            let wait = deadline.clone();
            let end = matches!(command, Steer(Background)).then(|| replies.ended.subscribe());
            let mut task = tokio::spawn({
                let detached = DetachedWait {
                    deadline,
                    turn_end: end.clone(),
                };
                async move {
                    service
                        .send_turn(
                            owner.as_ref(),
                            &binding,
                            &input,
                            None,
                            command,
                            Some(detached),
                        )
                        .await
                }
            });
            // #2976: only the original response settles this prepared effect.
            // A replay sees uncertainty and never sends a second command.
            // If the turn already ended before the deadline, the task stops
            // waiting on the provider right now; finish its local settlement
            // instead of racing it against the caller's read.
            let result = tokio::select! {
                biased;
                done = &mut task => done,
                _ = wait => {
                    if end.is_some_and(|end| end.has_changed().unwrap_or(true)) {
                        task.await
                    } else {
                        prepared.state = AgentTurnEffectStateV1::Uncertain;
                        return Ok(prepared);
                    }
                }
            };
            result.map_err(|_| {
                AgentProviderCommandErrorV1::new("connection_closed", "app-server disconnected")
            })?
        } else {
            self.send_turn(provider, &binding, intent, admission, command, None)
                .await
        }
    }

    async fn send_turn<P: AgentProviderCommands + ?Sized>(
        &self,
        provider: &P,
        binding: &AgentInteractionBindingV1,
        intent: &AgentStartTurnIntentV1,
        admission: Option<&Admission>,
        command: TurnCommand,
        detached: Option<DetachedWait>,
    ) -> Result<AgentTurnEffectReceiptV1, AgentConversationErrorV1> {
        let probing = admission.and_then(Admission::quiet).is_some();
        // The first turn after a move carries the move's handover, unless a
        // turn of its own was read (#2857). The record keeps the message as it was sent.
        let unread = match command {
            Start(_) => self
                .store
                .unread_handovers(&intent.interaction_session_id, &intent.input)
                .await
                .map_err(|_| {
                    AgentProviderCommandErrorV1::new(
                        "agent_handover_unreadable",
                        "What the agent did before it moved couldn't be read, so nothing was sent.",
                    )
                    .never_sent()
                }),
            Steer(_) => Ok(Vec::new()),
        };
        let given = match unread {
            Ok(unread) => {
                let input = match self.cloud_messages.get() {
                    Some(check) => check.outbound(binding, intent, &unread).await,
                    None => handover::with_message(&unread, &intent.input),
                };
                Ok(AgentStartTurnIntentV1 {
                    input,
                    ..intent.clone()
                })
            }
            Err(e) => Err(e),
        };
        let (deadline, turn_end) = match detached {
            Some(DetachedWait { deadline, turn_end }) => (Some(deadline), turn_end),
            None => (None, None),
        };
        let (outcome, committed) = match (command, &given) {
            (_, Err(error)) => (Err(error.clone()), None),
            (Steer(Background), Ok(intent))
                if let Some(mut end) = turn_end
                    && let Some(wait) = deadline.clone() =>
            {
                let result = tokio::select! {
                    biased;
                    reply = provider.steer_turn(binding, intent) => reply,
                    _ = async { let _ = end.changed().await; wait.await } => {
                        Err(steer_unanswered(binding.provider_id.as_str()))
                    }
                };
                (result, None)
            }
            (Steer(policy), Ok(intent)) => (
                provider
                    .steer_turn(binding, intent)
                    .await
                    .map_err(|e| policy.records(e)),
                None,
            ),
            (Start(source), Ok(intent)) if admission.is_some() => {
                let (tx, rx) = tokio::sync::oneshot::channel();
                (
                    provider.start_reserved(binding, intent, source, rx).await,
                    Some(tx),
                )
            }
            (Start(ReservedInput::Queued), Ok(intent)) => {
                (provider.start_queued(binding, intent).await, None)
            }
            (Start(ReservedInput::Direct), Ok(intent)) => {
                (provider.start_turn(binding, intent).await, None)
            }
        };
        if matches!(command, Start(_))
            && let Some((replies, _)) = provider.turn_replies()
            && replies.starting.send_if_modified(|start| {
                start
                    .take_if(|(turn, _)| turn.client_message_id == intent.client_message_id)
                    .is_some()
            })
        {
            replies.refresh.notify_one();
        }
        let (state, receipt) = match &outcome {
            Ok(value) => (AgentTurnEffectStateV1::Accepted, value.clone()),
            Err(error) => (AgentTurnEffectStateV1::Failed, error.receipt()),
        };
        let mut deferred = admission.map(|a| {
            let failure = outcome.as_ref().err();
            let busy = failure.is_some_and(|e| e.code == "cloud_thread_busy");
            a.answered(busy || (probing && failure.is_some()));
            let retry = busy
                || (probing
                    && failure
                        .is_some_and(|e| e.code != dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE));
            let rows = match failure {
                Some(error) if !busy => provider.refusal_rows(error),
                _ => Vec::new(),
            };
            dure_app::AgentTurnAdmission { retry, rows }
        });
        // A direct sender already heard "unconfirmed". Keep the provider's
        // late refusal on their message without closing the running turn.
        if matches!(command, Steer(Direct))
            && deadline.is_some_and(|wait| wait.peek().is_some())
            && let Err(error) = &outcome
            && error.code != dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
        {
            deferred = Some(dure_app::AgentTurnAdmission {
                retry: false,
                rows: vec![dure_app::AgentTimelineItemBodyV1::Error {
                    code: "agent_conversation_provider_failed".into(),
                    message: error.detail.clone(),
                }],
            });
        }
        let completion = AgentCompleteTurnEffectV1 {
            schema_version: intent.schema_version,
            interaction_session_id: intent.interaction_session_id.clone(),
            runtime: intent.runtime.clone(),
            client_message_id: intent.client_message_id.clone(),
            state,
            provider_receipt: Some(receipt),
            updated_at_ms: now_ms()?,
        };
        let completed =
            if matches!(command, Steer(Background | Work)) && provider.turn_replies().is_some() {
                self.store
                    .complete_agent_background_steer(&completion)
                    .await?
            } else {
                self.store
                    .complete_agent_turn_effect_with_admission(&completion, deferred)
                    .await?
            };
        self.accepted(binding, &completed);
        // The effect of an unconfirmed input names the message's own row, and
        // other rows were written after it.
        if outcome.is_err() {
            self.announce_queue_change(&intent.interaction_session_id)
                .await;
        } else if admission.is_some() || provider.turn_replies().is_some() {
            self.publish_after_commit(
                intent.interaction_session_id.clone(),
                completed.timeline_cursor.clone(),
                vec![AgentConversationNotificationKindV1::Timeline],
            );
        }
        if let Some(tx) = committed {
            let _ = tx.send(());
        }
        // The provider's event stream may have already confirmed acceptance
        // before a broken transport dropped the command reply (#4301).
        if completed.state == AgentTurnEffectStateV1::Accepted {
            return Ok(completed);
        }
        outcome
            .map(|_| completed)
            .map_err(AgentConversationErrorV1::Provider)
    }

    /// Mid-turn steering: journal the user row into the running turn, then
    /// hand the message to the provider, which applies it at its next tool
    /// boundary. Same durable effect machinery as start_turn. A provider
    /// without a mid-turn channel is refused first, so no row says the
    /// message reached a turn it never could.
    pub async fn steer_turn<P>(
        &self,
        provider: &P,
        intent: &AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
    ) -> Result<AgentTurnEffectReceiptV1, AgentConversationErrorV1>
    where
        P: AgentProviderCommands + ?Sized,
    {
        self.steer_turn_from(provider, intent, origin, Direct).await
    }

    pub(crate) async fn steer_turn_from<P>(
        &self,
        provider: &P,
        intent: &AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
        policy: SteerPolicy,
    ) -> Result<AgentTurnEffectReceiptV1, AgentConversationErrorV1>
    where
        P: AgentProviderCommands + ?Sized,
    {
        if !provider.steers() {
            return Err(AgentConversationErrorV1::Provider(steer_unsupported()));
        }
        let prepared = self.store.record_agent_steer_intent(intent, origin).await?;
        // Someone sent this message and is shown what became of it.
        self.execute_turn(provider, prepared, None, Steer(policy))
            .await
    }

    /// Steers background/non-person input into a running turn only while that
    /// turn carries no person input. When the active turn carries a person
    /// input, the store refuses before recording anything so the caller queues
    /// the background input for the next turn.
    pub(crate) async fn steer_background_turn_from<P>(
        &self,
        provider: &P,
        intent: &AgentStartTurnIntentV1,
        notice: Option<&dure_app::AgentNoticeV1>,
    ) -> Result<AgentTurnEffectReceiptV1, AgentConversationErrorV1>
    where
        P: AgentProviderCommands + ?Sized,
    {
        if !provider.steers() {
            return Err(AgentConversationErrorV1::Provider(steer_unsupported()));
        }
        let prepared = self
            .store
            .record_agent_background_steer_intent_from(intent, notice)
            .await?;
        // Dure's own input: nobody would send it again.
        self.execute_turn(provider, prepared, None, Steer(Background))
            .await
    }

    pub fn on_accepted_input(&self, notify: impl Fn(&dure_app::AgentIdV1) + Send + Sync + 'static) {
        let _ = self.accepted_inputs.set(Box::new(notify));
    }

    fn accepted(&self, binding: &AgentInteractionBindingV1, receipt: &AgentTurnEffectReceiptV1) {
        if receipt.state == AgentTurnEffectStateV1::Accepted
            && let Some(listener) = self.accepted_inputs.get()
        {
            listener(&binding.agent_id);
        }
    }

    pub async fn answer_pending<P>(
        &self,
        provider: &P,
        intent: &AgentPendingAnswerIntentV1,
    ) -> Result<AgentPendingAnswerReceiptV1, AgentConversationErrorV1>
    where
        P: AgentProviderCommands + ?Sized,
    {
        let mut prepared = self.store.prepare_agent_pending_answer(intent).await?;
        if !prepared.newly_prepared {
            return Ok(prepared);
        }
        let binding = self
            .exact_binding(&intent.interaction_session_id, &intent.runtime)
            .await?;
        match provider
            .answer_pending(&binding, intent, &prepared.request)
            .await
        {
            Ok(provider_receipt) => {
                self.complete_pending_answer_success(
                    &intent.idempotency_key,
                    &intent.interaction_session_id,
                    provider_receipt,
                )
                .await
            }
            Err(error) if error.code == "answer_unconfirmed" => {
                prepared.state = AgentPendingAnswerStateV1::Uncertain;
                Ok(prepared)
            }
            Err(error) => {
                self.store
                    .complete_agent_pending_answer(&AgentCompletePendingAnswerV1 {
                        schema_version: intent.schema_version,
                        idempotency_key: intent.idempotency_key.clone(),
                        state: AgentPendingAnswerStateV1::Failed,
                        provider_receipt: Some(error.receipt()),
                        updated_at_ms: now_ms()?,
                    })
                    .await?;
                Err(AgentConversationErrorV1::Provider(error))
            }
        }
    }

    pub(crate) async fn complete_pending_answer_success(
        &self,
        idempotency_key: &str,
        interaction_session_id: &AgentInteractionSessionIdV1,
        provider_receipt: Value,
    ) -> Result<AgentPendingAnswerReceiptV1, AgentConversationErrorV1> {
        let receipt = self
            .store
            .complete_agent_pending_answer(&AgentCompletePendingAnswerV1 {
                schema_version: dure_app::AGENT_TIMELINE_SCHEMA_VERSION_V1,
                idempotency_key: idempotency_key.into(),
                state: AgentPendingAnswerStateV1::Succeeded,
                provider_receipt: Some(provider_receipt),
                updated_at_ms: now_ms()?,
            })
            .await?;
        let page = self
            .store
            .read_agent_timeline(&AgentTimelineReadRequestV1 {
                schema_version: dure_app::AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: interaction_session_id.clone(),
                direction: dure_app::AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 1,
            })
            .await?;
        if let AgentTimelineReadV1::Page { page } = page {
            self.publish_after_commit(
                interaction_session_id.clone(),
                page.final_cursor,
                vec![
                    AgentConversationNotificationKindV1::Timeline,
                    AgentConversationNotificationKindV1::PendingRequests,
                ],
            );
        }
        Ok(receipt)
    }

    pub async fn interrupt_turn<P>(
        &self,
        provider: &P,
        request: &AgentInterruptTurnRequestV1,
    ) -> Result<AgentInterruptTurnReceiptV1, AgentConversationErrorV1>
    where
        P: AgentProviderCommands + ?Sized,
    {
        request.validate()?;
        let binding = self
            .exact_binding(&request.interaction_session_id, &request.runtime)
            .await?;
        // Kept while the provider is asked: a Stop does not wait for the
        // store, and one a frozen provider never answers is kept all the
        // same. Where the provider ends the turn first, nothing is left to
        // keep.
        let kept = async {
            if provider.stops() {
                self.keep_stop_asked(request).await;
            }
        };
        let (provider_receipt, ()) = tokio::join!(provider.interrupt_turn(&binding, request), kept);
        let provider_receipt = provider_receipt?;
        Ok(AgentInterruptTurnReceiptV1 {
            request: request.clone(),
            provider_receipt,
            completed_at_ms: now_ms()?,
        })
    }

    pub(crate) async fn runs_in_cloud(
        &self,
        agent_id: &dure_app::AgentIdV1,
    ) -> Result<bool, AgentConversationErrorV1> {
        Ok(self.store.agent_runs_in_cloud(agent_id).await?)
    }

    /// Keeps that the person asked the running turn to stop: the replacement
    /// of its runtime then ends the turn as stopped instead of giving its
    /// messages again (#3633). A store that cannot keep it does not hold the
    /// Stop back.
    pub async fn keep_stop_asked(&self, request: &AgentInterruptTurnRequestV1) {
        if let Err(error) = self.store.record_agent_turn_stop_asked(request).await {
            tracing::warn!(error = %error, "a turn's Stop was not kept");
        }
    }

    async fn exact_binding(
        &self,
        interaction_session_id: &AgentInteractionSessionIdV1,
        runtime: &AgentProviderRuntimeFenceV1,
    ) -> Result<AgentInteractionBindingV1, AgentConversationErrorV1> {
        let binding = self
            .store
            .agent_interaction(interaction_session_id)
            .await?
            .ok_or_else(|| DomainStoreErrorV1::NotFound {
                entity: "agent_interaction",
                id: interaction_session_id.to_string(),
            })?;
        if binding.runtime != *runtime {
            return Err(DomainStoreErrorV1::IdentityConflict {
                entity: "agent_interaction_runtime",
                id: interaction_session_id.to_string(),
                reason: "command runtime is stale".into(),
            }
            .into());
        }
        Ok(binding)
    }

    pub(crate) async fn publish_goal_change(
        &self,
        agent_id: &dure_app::AgentIdV1,
    ) -> Result<(), AgentConversationErrorV1> {
        self.publish_projection_change(agent_id, AgentConversationNotificationKindV1::Goal)
            .await
    }

    pub(crate) async fn publish_projection_change(
        &self,
        agent_id: &dure_app::AgentIdV1,
        kind: AgentConversationNotificationKindV1,
    ) -> Result<(), AgentConversationErrorV1> {
        let Some(binding) = self.store.agent_interaction_for_agent(agent_id).await? else {
            return Ok(());
        };
        if let AgentTimelineReadV1::Page { page } = self
            .read(&AgentTimelineReadRequestV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 1,
            })
            .await?
        {
            self.publish_after_commit(
                binding.interaction_session_id,
                page.final_cursor,
                vec![kind],
            );
        }
        Ok(())
    }

    fn publish_after_commit(
        &self,
        interaction_session_id: AgentInteractionSessionIdV1,
        timeline_cursor: AgentTimelineCursorV1,
        kinds: Vec<AgentConversationNotificationKindV1>,
    ) {
        if kinds.is_empty() {
            return;
        }
        let is_state_change = kinds
            .iter()
            .any(|kind| *kind != AgentConversationNotificationKindV1::LiveText);
        let notification = AgentConversationNotificationV1 {
            interaction_session_id,
            timeline_cursor,
            kinds,
        };
        if is_state_change {
            let _ = self.state_notifications.send(notification.clone());
        }
        let _ = self.notifications.send(notification);
    }
}

impl From<AgentProviderCommandErrorV1> for AgentConversationErrorV1 {
    fn from(error: AgentProviderCommandErrorV1) -> Self {
        Self::Provider(error)
    }
}

fn now_ms() -> Result<i64, AgentConversationErrorV1> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| AgentConversationErrorV1::Clock)?;
    i64::try_from(duration.as_millis()).map_err(|_| AgentConversationErrorV1::Clock)
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests;
