use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use dure_app::{
    AGENT_PROMPT_STATE_EVIDENCE_KIND_V1, AGENT_TIMELINE_SCHEMA_VERSION_V1, AgentClientMessageIdV1,
    AgentConversationSummaryV1, AgentHeldHistoryEndV1, AgentHistoryHydrationDispositionV1,
    AgentHistorySnapshotV1, AgentInteractionBindingV1, AgentInteractionRequestIdV1,
    AgentInteractionSessionIdV1, AgentInterruptTurnRequestV1, AgentPendingAnswerIntentV1,
    AgentPendingRequestDraftV1, AgentPendingRequestKindV1, AgentPendingRequestV1,
    AgentPendingSnapshotV1, AgentPromptStateV1, AgentProviderEventCommitV1,
    AgentProviderEventIdentityV1, AgentProviderGapV1, AgentProviderMessageIdV1,
    AgentProviderRuntimeFenceV1, AgentStartTurnIntentV1, AgentTimelineItemBodyV1,
    AgentTimelineItemDraftV1, AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1, AgentTimelineMutationV1, AgentTimelineReadDirectionV1,
    AgentTimelineReadRequestV1, AgentTimelineReadV1, AgentTimelineStore, AgentTimelineStreamIdV1,
    AgentTimelineTextFragmentV1, AgentTimelineTextKindV1, AgentTimelineToolStateV1,
    AgentTurnFailureCauseV1, AgentTurnFailureReasonV1, AgentTurnIdV1, MAX_AGENT_HISTORY_ITEMS_V1,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::agent_conversation::{
    AgentConversationErrorV1, AgentConversationService, AgentProviderCommandErrorV1,
    AgentProviderCommandFuture, AgentProviderCommands, steer_unanswered,
};
use crate::claude_sdk_host_client::{
    ClaudeDch1Client, ClaudeDch1EventFrame, ClaudeDch1ProviderEvent, ClaudeDch1QueryIdentity,
};
use crate::managed_conversation_identity::ProviderConversationObserver;

use dure_provider_profile::transcript::{
    ProviderSessionSettings, read_claude_message_turn_settings,
};
use turn_settings::{ClaudeTurnSettingsTracker, TURN_SETTINGS_EVIDENCE_KIND, evidence_value};

/// What the ID of every row this bridge writes begins with.
pub(crate) const ITEM_ID_PREFIX: &str = "claude-item-";
const MAX_REPLAY_PAGES: usize = 1024;
const MAX_HISTORY_PAGES: usize = 64;
const MAX_HISTORY_BYTES: usize = 4 * 1024 * 1024;
/// How the host answers a history page of a Query whose history an earlier
/// attachment already reconciled and acknowledged.
const HISTORY_RELEASED: &str = "remote_history_page_released";

/// The Queries a backend is moving from an older build's host to its own,
/// by runtime generation (#2553): a restart on the same conversation, which
/// the conversation is not to show. Kept in memory for the move's length.
#[derive(Default)]
pub(crate) struct ClaudeQueryMoves(std::sync::Mutex<std::collections::BTreeSet<String>>);

impl ClaudeQueryMoves {
    pub(crate) fn begin(&self, runtime_generation: &str) {
        if let Ok(mut moving) = self.0.lock() {
            moving.insert(runtime_generation.to_owned());
        }
    }

    pub(crate) fn end(&self, runtime_generation: &str) {
        if let Ok(mut moving) = self.0.lock() {
            moving.remove(runtime_generation);
        }
    }

    pub(crate) fn contains(&self, runtime_generation: &str) -> bool {
        self.0
            .lock()
            .is_ok_and(|moving| moving.contains(runtime_generation))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeTimelineBridgeError {
    reason: String,
    /// The host was sent the request and gave no response: it may have
    /// taken it.
    unanswered: bool,
}

impl ClaudeTimelineBridgeError {
    fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            unanswered: false,
        }
    }

    pub fn reason(&self) -> &str {
        &self.reason
    }
}

impl std::fmt::Display for ClaudeTimelineBridgeError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "dure_claude_timeline_bridge_{}", self.reason)
    }
}

impl std::error::Error for ClaudeTimelineBridgeError {}

pub type ClaudeDch1TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Value, ClaudeTimelineBridgeError>> + Send + 'a>>;

pub trait ClaudeDch1Transport: Send + Sync {
    fn connection_open(&self) -> bool {
        true
    }

    fn compacting_since(&self, _identity: &ClaudeDch1QueryIdentity) -> Option<u64> {
        None
    }

    fn call<'a>(&'a self, action: &'a str, payload: Value) -> ClaudeDch1TransportFuture<'a>;
}

impl ClaudeDch1Transport for ClaudeDch1Client {
    fn connection_open(&self) -> bool {
        self.terminal().borrow().is_none()
    }

    fn compacting_since(&self, identity: &ClaudeDch1QueryIdentity) -> Option<u64> {
        ClaudeDch1Client::compacting_since(self, identity)
    }

    fn call<'a>(&'a self, action: &'a str, payload: Value) -> ClaudeDch1TransportFuture<'a> {
        Box::pin(async move {
            self.request(action, payload)
                .await
                .map_err(|error| ClaudeTimelineBridgeError {
                    reason: error.reason().into(),
                    unanswered: error.is_unanswered(),
                })
        })
    }
}

/// One interaction projection over a shared DCH1 transport. The transport is
/// cloned from the backend's single SDK-host connection; this bridge never
/// opens a per-pane Node connection or process.
pub struct ClaudeTimelineBridge<S, T> {
    /// Told each Claude conversation this bridge commits for its Query.
    conversation_observer: Option<Arc<dyn ProviderConversationObserver>>,
    moves: Option<Arc<ClaudeQueryMoves>>,
    /// Set once this bridge committed its Query's exit: the host no longer
    /// runs the Query, so no input sent through this bridge can reach Claude.
    exited: AtomicBool,
    idle: AtomicBool,
    history_released: AtomicBool,
    replay_gap_observed: AtomicBool,
    identity: ClaudeDch1QueryIdentity,
    interaction_session_id: AgentInteractionSessionIdV1,
    service: Arc<AgentConversationService<S>>,
    transport: T,
    /// The Claude state directory whose `projects` hold the Query's
    /// transcript, where a continued history finds where the held rows end.
    transcript_home: Option<PathBuf>,
    /// Tracks in-place model/effort confirmation evidence for Queries whose
    /// SDK host supports `take_turn_settings` (#2718).
    turn_settings: ClaudeTurnSettingsTracker,
}

impl<S, T> ClaudeTimelineBridge<S, T>
where
    S: AgentTimelineStore + 'static,
    T: ClaudeDch1Transport,
{
    pub fn new(
        service: Arc<AgentConversationService<S>>,
        transport: T,
        interaction_session_id: AgentInteractionSessionIdV1,
        identity: ClaudeDch1QueryIdentity,
    ) -> Result<Self, ClaudeTimelineBridgeError> {
        identity
            .validate()
            .map_err(|error| ClaudeTimelineBridgeError::new(error.reason()))?;
        Ok(Self {
            conversation_observer: None,
            moves: None,
            idle: AtomicBool::new(false),
            exited: AtomicBool::new(false),
            history_released: AtomicBool::new(false),
            replay_gap_observed: AtomicBool::new(false),
            identity,
            interaction_session_id,
            service,
            transport,
            transcript_home: None,
            turn_settings: ClaudeTurnSettingsTracker::default(),
        })
    }

    /// Reads the Query's transcript under `home`, Claude's state directory
    /// for the Query's account, to place a continued history's gap.
    #[must_use]
    pub fn with_transcript_home(mut self, home: Option<PathBuf>) -> Self {
        self.transcript_home = home;
        self
    }

    /// The Queries moving to this build's host, whose end writes no row.
    pub(crate) fn with_moves(mut self, moves: Arc<ClaudeQueryMoves>) -> Self {
        self.moves = Some(moves);
        self
    }

    /// Tells `observer` each Claude conversation this bridge commits.
    #[must_use]
    pub fn with_conversation_observer(
        mut self,
        observer: Option<Arc<dyn ProviderConversationObserver>>,
    ) -> Self {
        self.conversation_observer = observer;
        self
    }

    pub fn identity(&self) -> &ClaudeDch1QueryIdentity {
        &self.identity
    }

    /// Whether this bridge committed its Query's exit.
    pub fn query_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    pub fn validate_attached_snapshot(
        &self,
        snapshot: &Value,
    ) -> Result<(), ClaudeTimelineBridgeError> {
        let queries = object(snapshot, "snapshot_invalid")?
            .get("queries")
            .and_then(Value::as_array)
            .ok_or_else(|| ClaudeTimelineBridgeError::new("snapshot_invalid"))?;
        let found = queries.iter().find(|query| {
            object(query, "snapshot_invalid")
                .ok()
                .and_then(|query| query.get("identity"))
                .and_then(|identity| {
                    serde_json::from_value::<ClaudeDch1QueryIdentity>(identity.clone()).ok()
                })
                .is_some_and(|identity| identity == self.identity)
        });
        let Some(query) = found else {
            return Err(ClaudeTimelineBridgeError::new("query_missing"));
        };
        self.idle.store(
            query.get("state").and_then(Value::as_str) == Some("waiting_for_input"),
            Ordering::Release,
        );
        if let Some(session_id) = query.get("providerSessionId").and_then(Value::as_str) {
            self.turn_settings.note_provider_session_id(session_id);
        }
        if query.get("takesTurnSettings").and_then(Value::as_bool) == Some(true) {
            self.turn_settings.mark_adopted();
        }
        Ok(())
    }

    /// Replays every uncommitted private event, commits it canonically, and
    /// only then acknowledges the DCH1 source cursor. The final complete
    /// pending snapshot converges the durable projection without resending a
    /// prompt.
    pub async fn reconcile(&self) -> Result<(), ClaudeTimelineBridgeError> {
        self.reconcile_history().await?;
        self.reconcile_provider_projection().await
    }

    /// Commits only the private live replay owned by a Query that attachment
    /// cleanup has already retired. It never claims that an incomplete
    /// provider transcript was hydrated.
    pub(crate) async fn reconcile_retired_provider_projection(
        &self,
    ) -> Result<(), ClaudeTimelineBridgeError> {
        self.reconcile_provider_projection().await
    }

    async fn reconcile_provider_projection(&self) -> Result<(), ClaudeTimelineBridgeError> {
        self.hydrate_turn_settings_if_needed().await;
        let runtime = self.runtime_fence();
        let mut after = self
            .service
            .provider_cursor(&self.interaction_session_id, &runtime)
            .await
            .map_err(conversation_error)?
            .committed_through_sequence;
        let mut pages = 0_usize;
        let mut last_acknowledged = None;
        loop {
            loop {
                pages += 1;
                if pages > MAX_REPLAY_PAGES {
                    return Err(ClaudeTimelineBridgeError::new("replay_page_limit"));
                }
                let response = self
                    .transport
                    .call(
                        "replay",
                        json!({
                            "identity": self.identity,
                            "afterSequence": after,
                        }),
                    )
                    .await?;
                let page = replay_page(&response)?;
                if let Some((requested_after, dropped_through)) = page.gap {
                    if requested_after != after {
                        return Err(ClaudeTimelineBridgeError::new("gap_cursor_mismatch"));
                    }
                    self.service
                        .record_provider_gap(&AgentProviderGapV1 {
                            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                            interaction_session_id: self.interaction_session_id.clone(),
                            runtime: runtime.clone(),
                            requested_after_sequence: requested_after,
                            dropped_through_sequence: dropped_through,
                            observed_at_ms: now_ms()?,
                        })
                        .await
                        .map_err(conversation_error)?;
                    self.replay_gap_observed.store(true, Ordering::Release);
                    after = dropped_through;
                }
                let prior_after = after;
                let page_has_more = page.has_more;
                let page_latest_sequence = page.latest_sequence;
                for event in page.events {
                    if event.sequence != after + 1 {
                        return Err(ClaudeTimelineBridgeError::new("replay_sequence_unordered"));
                    }
                    let terminal = event.kind == "query_exited";
                    self.commit_event(&event, false).await?;
                    after = event.sequence;
                    if terminal {
                        if page_has_more || page_latest_sequence != after {
                            return Err(ClaudeTimelineBridgeError::new("terminal_event_not_final"));
                        }
                        self.reconcile_terminal_pending(&runtime, after).await?;
                        self.ack(after).await?;
                        return Ok(());
                    }
                }
                if after > prior_after {
                    self.ack(after).await?;
                    last_acknowledged = Some(after);
                }
                if page_has_more {
                    if after == prior_after {
                        return Err(ClaudeTimelineBridgeError::new("replay_stalled"));
                    }
                    continue;
                }
                if after != page_latest_sequence {
                    return Err(ClaudeTimelineBridgeError::new("replay_incomplete"));
                }
                break;
            }
            let pending = self.load_pending_snapshot().await?;
            if pending.observed_through_sequence < after {
                return Err(ClaudeTimelineBridgeError::new(
                    "pending_snapshot_cursor_stale",
                ));
            }
            if pending.observed_through_sequence > after {
                continue;
            }
            self.service
                .reconcile_pending_snapshot(&AgentPendingSnapshotV1 {
                    schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                    interaction_session_id: self.interaction_session_id.clone(),
                    runtime: runtime.clone(),
                    observed_through_sequence: after,
                    requests: pending.requests,
                    observed_at_ms: now_ms()?,
                })
                .await
                .map_err(conversation_error)?;
            if after > 0 && last_acknowledged != Some(after) {
                self.ack(after).await?;
            }
            return Ok(());
        }
    }

    async fn reconcile_history(&self) -> Result<(), ClaudeTimelineBridgeError> {
        if self.history_released.load(Ordering::Acquire) {
            return Ok(());
        }
        let authority = self
            .service
            .history_hydration_authority(&self.interaction_session_id)
            .await
            .map_err(conversation_error)?;
        let binding = authority.binding;
        if binding.interaction_session_id != self.interaction_session_id
            || binding.runtime != self.runtime_fence()
        {
            return Err(ClaudeTimelineBridgeError::new("history_binding_stale"));
        }
        let continuing = match authority.disposition {
            AgentHistoryHydrationDispositionV1::Complete
            | AgentHistoryHydrationDispositionV1::KnownGap => {
                self.release_history().await?;
                return Ok(());
            }
            AgentHistoryHydrationDispositionV1::Seedable => false,
            AgentHistoryHydrationDispositionV1::Continuable => true,
        };
        let provider_conversation_ref = binding
            .provider_conversation_ref
            .as_deref()
            .ok_or_else(|| ClaudeTimelineBridgeError::new("history_identity_missing"))?;
        let items = match self.read_history(provider_conversation_ref).await {
            Ok(Some(items)) => items,
            // Provider history is a replaceable projection, not an admission
            // requirement for the live Query. Preserve the binding's history
            // state and continue from live replay.
            Ok(None) => return self.release_history().await,
            // The host lets a Query's history go once an attachment
            // reconciled it; a later attachment of the same Query has nothing
            // left to read.
            Err(error) if error.reason() == HISTORY_RELEASED => {
                self.history_released.store(true, Ordering::Release);
                return Ok(());
            }
            Err(error) => return Err(error),
        };

        let held_history_end = if continuing {
            self.held_history_end(
                authority.newest_provider_message_id,
                provider_conversation_ref,
                &items,
            )
            .await
        } else {
            None
        };
        let snapshot = AgentHistorySnapshotV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            binding,
            items,
            observed_at_ms: now_ms()?,
            held_history_end,
        };
        if continuing {
            // The provider may have continued the conversation outside this
            // timeline, as a Terminal does between two Chat sessions.
            self.service
                .continue_history(&snapshot)
                .await
                .map_err(conversation_error)?;
        } else {
            let receipt = self
                .service
                .reconcile_history(&snapshot)
                .await
                .map_err(conversation_error)?;
            // The newest window of a longer history commits behind its
            // boundary and leaves the history incomplete; anything else must
            // complete it.
            if !receipt.binding.history_complete && !snapshot.omits_older_history() {
                return Err(ClaudeTimelineBridgeError::new("history_commit_incomplete"));
            }
        }
        self.release_history().await
    }

    /// Where the records of the timeline's newest provider message end in the
    /// Query's transcript, when the history read does not reach that message
    /// but opens at a place in the transcript: the store then places the gap
    /// between them, which a view pages the skipped history into. `None`
    /// leaves the gap at no place, as when the transcript is not on this
    /// machine.
    async fn held_history_end(
        &self,
        newest: Option<AgentProviderMessageIdV1>,
        provider_conversation_ref: &str,
        items: &[AgentTimelineItemDraftV1],
    ) -> Option<AgentHeldHistoryEndV1> {
        let newest = newest?;
        let resumed_at = items
            .first()
            .and_then(|item| item.body.transcript_history_start())
            .and_then(|start| u64::try_from(start).ok())?;
        if items
            .iter()
            .any(|item| item.provider_message_id.as_ref() == Some(&newest))
        {
            return None;
        }
        let projects = self.transcript_home.as_ref()?.join("projects");
        let conversation = provider_conversation_ref.to_owned();
        let message = newest.as_str().to_owned();
        let end = tokio::task::spawn_blocking(move || {
            dure_provider_profile::transcript::claude_message_end_cursor(
                &projects,
                &conversation,
                &message,
                resumed_at,
            )
        })
        .await
        .ok()?
        .ok()??;
        Some(AgentHeldHistoryEndV1 {
            provider_message_id: newest,
            transcript_offset: i64::try_from(end).ok()?,
        })
    }

    /// The provider history the host read when it bound this Query, or `None`
    /// when the host could not read it.
    async fn read_history(
        &self,
        provider_conversation_ref: &str,
    ) -> Result<Option<Vec<AgentTimelineItemDraftV1>>, ClaudeTimelineBridgeError> {
        let mut offset = 0_usize;
        let mut pages = 0_usize;
        let mut bytes = 0_usize;
        let mut items = Vec::new();
        loop {
            pages += 1;
            if pages > MAX_HISTORY_PAGES {
                return Err(ClaudeTimelineBridgeError::new("history_page_limit"));
            }
            let response = self
                .transport
                .call(
                    "history_page",
                    json!({ "identity": self.identity, "offset": offset }),
                )
                .await?;
            match history_page(&response, offset)? {
                HistoryPage::Incomplete => return Ok(None),
                HistoryPage::Complete {
                    page_items,
                    next_offset,
                    has_more,
                } => {
                    for (wire_bytes, raw) in page_items {
                        bytes = bytes.checked_add(wire_bytes).ok_or_else(|| {
                            ClaudeTimelineBridgeError::new("history_bounds_exceeded")
                        })?;
                        if bytes > MAX_HISTORY_BYTES || items.len() >= MAX_AGENT_HISTORY_ITEMS_V1 {
                            return Err(ClaudeTimelineBridgeError::new("history_bounds_exceeded"));
                        }
                        items.push(history_item(provider_conversation_ref, raw)?);
                    }
                    if has_more {
                        if next_offset <= offset {
                            return Err(ClaudeTimelineBridgeError::new("history_page_stalled"));
                        }
                        offset = next_offset;
                        continue;
                    }
                    if next_offset != items.len() {
                        return Err(ClaudeTimelineBridgeError::new(
                            "history_snapshot_incomplete",
                        ));
                    }
                    return Ok(Some(items));
                }
            }
        }
    }

    async fn release_history(&self) -> Result<(), ClaudeTimelineBridgeError> {
        self.transport
            .call("ack_history", json!({ "identity": self.identity }))
            .await?;
        self.history_released.store(true, Ordering::Release);
        Ok(())
    }

    /// Commits one push event from the shared client's central dispatcher.
    /// Callers route frames by identity; a duplicate replay remains harmless.
    pub async fn ingest_pushed(
        &self,
        frame: &ClaudeDch1EventFrame,
    ) -> Result<bool, ClaudeTimelineBridgeError> {
        if frame.identity != self.identity {
            return Ok(false);
        }
        self.hydrate_turn_settings_if_needed().await;
        let cursor = self
            .service
            .provider_cursor(&self.interaction_session_id, &self.runtime_fence())
            .await
            .map_err(conversation_error)?;
        if frame.event.sequence <= cursor.committed_through_sequence {
            self.commit_event(&frame.event, true).await?;
            if frame.event.kind == "query_exited" {
                self.reconcile_terminal_pending(&cursor.runtime, cursor.committed_through_sequence)
                    .await?;
            }
            self.ack(cursor.committed_through_sequence).await?;
            return Ok(true);
        }
        if frame.event.sequence > cursor.committed_through_sequence + 1 {
            self.reconcile().await?;
            return Ok(true);
        }
        self.commit_event(&frame.event, false).await?;
        if frame.event.kind == "query_exited" {
            self.reconcile_terminal_pending(&cursor.runtime, frame.event.sequence)
                .await?;
        }
        self.ack(frame.event.sequence).await?;
        Ok(true)
    }

    async fn hydrate_turn_settings_if_needed(&self) {
        if !self.turn_settings.needs_hydration() {
            return;
        }
        let Ok(AgentTimelineReadV1::Page { page }) = self
            .service
            .read(&AgentTimelineReadRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: self.interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 128,
            })
            .await
        else {
            return;
        };
        if let Some(session_id) = page.binding.provider_conversation_ref.as_deref() {
            self.turn_settings.note_provider_session_id(session_id);
        }
        self.turn_settings.hydrate_from_timeline(&page.rows);
    }

    /// Reads the recorded model and effort of the just-finished main-thread
    /// assistant reply from Claude's JSONL transcript (#2718).
    async fn recorded_turn_settings(
        &self,
        target_message_ids: Vec<String>,
    ) -> Option<ProviderSessionSettings> {
        let home = self.transcript_home.clone()?;
        let session_id = match self.turn_settings.provider_session_id() {
            Some(session_id) => session_id,
            None => {
                self.service
                    .binding(&self.interaction_session_id)
                    .await
                    .ok()??
                    .provider_conversation_ref?
            }
        };
        tokio::task::spawn_blocking(move || {
            read_claude_message_turn_settings(&home, &session_id, &target_message_ids)
        })
        .await
        .ok()?
    }

    async fn commit_event(
        &self,
        event: &ClaudeDch1ProviderEvent,
        duplicate: bool,
    ) -> Result<(), ClaudeTimelineBridgeError> {
        let recorded_turn_settings = if !duplicate && event.kind == "turn_completed" {
            match self.turn_settings.turn_assistant_message_ids() {
                Some(ids) => self.recorded_turn_settings(ids).await,
                None => None,
            }
        } else {
            None
        };
        let observed_at_ms = now_ms()?;
        let mut commit = map_event(
            &self.interaction_session_id,
            &self.identity,
            event,
            observed_at_ms,
        )?;
        let turn_settings_plan = if duplicate {
            None
        } else {
            event.payload.as_object().map(|payload| {
                self.turn_settings
                    .plan(&event.kind, payload, recorded_turn_settings)
            })
        };
        if let Some((phase, settings)) = turn_settings_plan
            .as_ref()
            .and_then(|plan| plan.evidence.as_ref())
        {
            commit.mutations.push(AgentTimelineMutationV1::Append {
                item: item(
                    &self.identity,
                    event.sequence,
                    "turn-settings",
                    AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: "provider.claude".into(),
                        kind: TURN_SETTINGS_EVIDENCE_KIND.into(),
                        value: evidence_value(phase, settings),
                    },
                    None,
                    None,
                    observed_at_ms,
                )?,
            });
        }
        // A Query that moves to this build's host ends without a word: the
        // conversation goes on there at once, so no row says its session
        // ended, and the next launch's start adds none either (#2553).
        if event.kind == "query_exited"
            && self
                .moves
                .as_ref()
                .is_some_and(|moves| moves.contains(&self.identity.runtime_generation))
        {
            commit.mutations.clear();
        }
        self.service
            .commit_provider_event(&commit)
            .await
            .map_err(conversation_error)?;
        if !duplicate {
            match event.kind.as_str() {
                "user_message_accepted" | "turn_started" | "query_exited" => {
                    self.idle.store(false, Ordering::Release)
                }
                "turn_completed" | "turn_failed" | "provider_turn_failed" => {
                    self.idle.store(true, Ordering::Release)
                }
                _ => {}
            }
        }
        if let Some(plan) = turn_settings_plan {
            plan.apply(&self.turn_settings);
        }
        if let Some(observer) = &self.conversation_observer {
            for mutation in &commit.mutations {
                if let AgentTimelineMutationV1::EstablishProviderConversation {
                    provider_conversation_ref,
                    ..
                } = mutation
                {
                    observer.conversation_recorded(provider_conversation_ref);
                }
            }
        }
        if event.kind == "turn_completed" {
            self.backfill_replay_gap_from_transcript().await;
        }
        if event.kind == "query_exited" {
            self.exited.store(true, Ordering::Release);
        }
        Ok(())
    }

    /// Backfills assistant message rows in the just-finished turn from Claude's
    /// own JSONL transcript when a Host replay gap (`provider_replay_gap`)
    /// dropped streamed fragments during backend handover (#2565).
    async fn backfill_replay_gap_from_transcript(&self) {
        let Some(transcript_home) = self.transcript_home.as_ref() else {
            return;
        };
        let Ok(AgentTimelineReadV1::Page { page }) = self
            .service
            .read(&AgentTimelineReadRequestV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: self.interaction_session_id.clone(),
                direction: AgentTimelineReadDirectionV1::Tail,
                cursor: None,
                limit: 128,
            })
            .await
        else {
            return;
        };
        if !self.replay_gap_observed.load(Ordering::Acquire) && page.binding.history_complete {
            return;
        }
        let Some(conversation_ref) = page.binding.provider_conversation_ref.clone() else {
            return;
        };

        let mut saw_gap = false;
        let mut assistant_rows: std::collections::BTreeMap<
            String,
            Vec<(AgentTimelineItemIdV1, String)>,
        > = std::collections::BTreeMap::new();
        let mut skipped_completed = false;
        for row in page.rows.iter().rev() {
            match &row.item.body {
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnCompleted,
                    ..
                } if !skipped_completed => {
                    skipped_completed = true;
                }
                AgentTimelineItemBodyV1::Lifecycle {
                    state:
                        AgentTimelineLifecycleStateV1::TurnStarted
                        | AgentTimelineLifecycleStateV1::TurnCompleted
                        | AgentTimelineLifecycleStateV1::TurnFailed
                        | AgentTimelineLifecycleStateV1::TurnCanceled,
                    ..
                }
                | AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::User,
                    ..
                } => break,
                AgentTimelineItemBodyV1::HistoryBoundary { reason, .. }
                    if reason == "provider_replay_gap" =>
                {
                    saw_gap = true;
                }
                AgentTimelineItemBodyV1::Message {
                    role: AgentTimelineMessageRoleV1::Assistant,
                    markdown,
                } => {
                    if let Some(provider_message_id) = row.item.provider_message_id.as_ref() {
                        assistant_rows
                            .entry(provider_message_id.as_str().to_owned())
                            .or_default()
                            .push((row.item.item_id.clone(), markdown.clone()));
                    }
                }
                _ => {}
            }
        }
        if !saw_gap || assistant_rows.is_empty() {
            self.replay_gap_observed.store(false, Ordering::Release);
            return;
        }
        let projects = transcript_home.join("projects");
        for (provider_message_id, mut rows) in assistant_rows {
            // We scanned newest-first, so reverse to chronological block order.
            rows.reverse();
            let projects = projects.clone();
            let conversation_ref = conversation_ref.clone();
            let message_id = provider_message_id.clone();
            let Ok(Ok(texts)) = tokio::task::spawn_blocking(move || {
                dure_provider_profile::transcript::claude_assistant_message_texts(
                    &projects,
                    &conversation_ref,
                    &message_id,
                )
            })
            .await
            else {
                continue;
            };
            if texts.is_empty() {
                continue;
            }
            if rows.len() == texts.len() {
                for ((item_id, existing), full) in rows.into_iter().zip(texts) {
                    if full.len() > existing.len() {
                        let _ = self
                            .service
                            .backfill_assistant_message(
                                &self.interaction_session_id,
                                &page.binding.timeline_epoch,
                                &item_id,
                                &full,
                            )
                            .await;
                    }
                }
            } else if rows.len() == 1 {
                let (item_id, existing) = rows.remove(0);
                let full = texts.join("\n\n");
                if full.len() > existing.len() {
                    let _ = self
                        .service
                        .backfill_assistant_message(
                            &self.interaction_session_id,
                            &page.binding.timeline_epoch,
                            &item_id,
                            &full,
                        )
                        .await;
                }
            }
        }
        self.replay_gap_observed.store(false, Ordering::Release);
    }

    async fn ack(&self, sequence: i64) -> Result<(), ClaudeTimelineBridgeError> {
        self.transport
            .call(
                "ack",
                json!({
                    "identity": self.identity,
                    "sequence": sequence,
                }),
            )
            .await?;
        Ok(())
    }

    async fn load_pending_snapshot(&self) -> Result<PendingSnapshot, ClaudeTimelineBridgeError> {
        let pending = self
            .transport
            .call("pending_snapshot", json!({ "identity": self.identity }))
            .await?;
        pending_snapshot(&pending)
    }

    async fn reconcile_terminal_pending(
        &self,
        runtime: &AgentProviderRuntimeFenceV1,
        terminal_sequence: i64,
    ) -> Result<(), ClaudeTimelineBridgeError> {
        let pending = self.load_pending_snapshot().await?;
        if pending.observed_through_sequence != terminal_sequence {
            return Err(ClaudeTimelineBridgeError::new(
                "terminal_pending_snapshot_cursor_mismatch",
            ));
        }
        self.service
            .reconcile_pending_snapshot(&AgentPendingSnapshotV1 {
                schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
                interaction_session_id: self.interaction_session_id.clone(),
                runtime: runtime.clone(),
                observed_through_sequence: terminal_sequence,
                requests: pending.requests,
                observed_at_ms: now_ms()?,
            })
            .await
            .map_err(conversation_error)?;
        Ok(())
    }

    fn runtime_fence(&self) -> AgentProviderRuntimeFenceV1 {
        AgentProviderRuntimeFenceV1 {
            runtime_generation: self.identity.runtime_generation.clone(),
            provider_epoch: self.identity.query_epoch.clone(),
        }
    }

    fn command_identity(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<Value, AgentProviderCommandErrorV1> {
        if binding.interaction_session_id != self.interaction_session_id
            || binding.runtime != self.runtime_fence()
        {
            return Err(AgentProviderCommandErrorV1::new(
                "stale_runtime",
                "Claude bridge binding does not match its Query",
            ));
        }
        serde_json::to_value(&self.identity)
            .map_err(|error| AgentProviderCommandErrorV1::new("identity_encode", error.to_string()))
    }
}

impl<S, T> AgentProviderCommands for ClaudeTimelineBridge<S, T>
where
    S: AgentTimelineStore + 'static,
    T: ClaudeDch1Transport,
{
    fn attached_idle(&self) -> bool {
        self.idle.load(Ordering::Acquire)
    }

    fn connection_open(&self) -> bool {
        !self.query_exited() && self.transport.connection_open()
    }

    fn compacting_since_ms(&self) -> Option<u64> {
        self.transport.compacting_since(&self.identity)
    }

    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            let identity = self.command_identity(binding)?;
            self.transport
                .call(
                    "start_turn",
                    json!({
                        "identity": identity,
                        "turn": {
                            "clientMessageId": intent.client_message_id,
                            "input": intent.input,
                        },
                    }),
                )
                .await
                .map_err(start_error)
        })
    }

    fn steers(&self) -> bool {
        true
    }

    fn steer_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            let identity = self.command_identity(binding)?;
            self.transport
                .call(
                    "steer_turn",
                    json!({
                        "identity": identity,
                        "turn": {
                            "clientMessageId": intent.client_message_id,
                            "input": intent.input,
                        },
                    }),
                )
                .await
                .map_err(steer_error)
        })
    }

    fn answer_pending<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentPendingAnswerIntentV1,
        request: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            let identity = self.command_identity(binding)?;
            let mut answer = intent.answer.as_object().cloned().ok_or_else(|| {
                AgentProviderCommandErrorV1::new("answer_invalid", "answer must be an object")
            })?;
            answer.insert(
                "requestId".into(),
                Value::String(intent.request_id.to_string()),
            );
            answer.insert(
                "clientMessageId".into(),
                Value::String(intent.client_message_id.to_string()),
            );
            answer.insert(
                "kind".into(),
                Value::String(
                    match request.request.kind {
                        AgentPendingRequestKindV1::Permission => "permission",
                        AgentPendingRequestKindV1::Question => "question",
                    }
                    .into(),
                ),
            );
            self.transport
                .call(
                    "answer_interaction",
                    json!({ "identity": identity, "answer": answer }),
                )
                .await
                .map_err(provider_error)
        })
    }

    fn interrupt_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            let identity = self.command_identity(binding)?;
            self.transport
                .call(
                    "interrupt_turn",
                    json!({
                        "identity": identity,
                        "request": {
                            "clientMessageId": request.client_message_id,
                            "interruptRequestId": request.interrupt_request_id,
                        },
                    }),
                )
                .await
                .map_err(provider_error)
        })
    }
}

struct ReplayPage {
    events: Vec<ClaudeDch1ProviderEvent>,
    gap: Option<(i64, i64)>,
    has_more: bool,
    latest_sequence: i64,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum HistoryPageWire {
    Complete {
        #[serde(rename = "hasMore")]
        has_more: bool,
        items: Vec<Value>,
        #[serde(rename = "nextOffset")]
        next_offset: usize,
        offset: usize,
    },
    Incomplete {
        #[serde(rename = "hasMore")]
        has_more: bool,
        items: Vec<Value>,
        #[serde(rename = "nextOffset")]
        next_offset: usize,
        offset: usize,
        reason: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HistoryItemWire {
    source_id: String,
    provider_message_id: Option<String>,
    body: AgentTimelineItemBodyV1,
    created_at_ms: i64,
}

enum HistoryPage {
    Complete {
        /// Each item with the size it arrived in: the snapshot bound covers
        /// what the host sent, not a re-encoding of it.
        page_items: Vec<(usize, HistoryItemWire)>,
        next_offset: usize,
        has_more: bool,
    },
    Incomplete,
}

fn history_page(
    value: &Value,
    expected_offset: usize,
) -> Result<HistoryPage, ClaudeTimelineBridgeError> {
    let page: HistoryPageWire = serde_json::from_value(value.clone())
        .map_err(|_| ClaudeTimelineBridgeError::new("history_page_invalid"))?;
    match page {
        HistoryPageWire::Incomplete {
            has_more,
            items,
            next_offset,
            offset,
            reason,
        } => {
            if expected_offset != 0
                || offset != 0
                || next_offset != 0
                || has_more
                || !items.is_empty()
                || !safe_history_reason(&reason)
            {
                return Err(ClaudeTimelineBridgeError::new("history_page_invalid"));
            }
            Ok(HistoryPage::Incomplete)
        }
        HistoryPageWire::Complete {
            has_more,
            items,
            next_offset,
            offset,
        } => {
            if offset != expected_offset
                || next_offset != offset.saturating_add(items.len())
                || (has_more && items.is_empty())
            {
                return Err(ClaudeTimelineBridgeError::new("history_page_invalid"));
            }
            let page_items = items
                .into_iter()
                .map(|item| {
                    let wire_bytes = serde_json::to_vec(&item)
                        .map_err(|_| ClaudeTimelineBridgeError::new("history_item_invalid"))?
                        .len();
                    let item = serde_json::from_value::<HistoryItemWire>(item)
                        .map_err(|_| ClaudeTimelineBridgeError::new("history_page_invalid"))?;
                    Ok((wire_bytes, item))
                })
                .collect::<Result<Vec<_>, ClaudeTimelineBridgeError>>()?;
            Ok(HistoryPage::Complete {
                page_items,
                next_offset,
                has_more,
            })
        }
    }
}

fn history_item(
    provider_conversation_ref: &str,
    raw: HistoryItemWire,
) -> Result<AgentTimelineItemDraftV1, ClaudeTimelineBridgeError> {
    if raw.created_at_ms < 0 {
        return Err(ClaudeTimelineBridgeError::new("history_item_invalid"));
    }
    let item_id = AgentTimelineItemIdV1::new(format!(
        "claude-history-{}",
        digest(&(provider_conversation_ref, &raw.source_id))?
    ))
    .map_err(|_| ClaudeTimelineBridgeError::new("history_item_identity_invalid"))?;
    let provider_message_id = raw
        .provider_message_id
        .as_deref()
        .map(provider_message_id)
        .transpose()?;
    Ok(AgentTimelineItemDraftV1 {
        item_id,
        turn_id: None,
        client_message_id: None,
        provider_message_id,
        body: raw.body,
        created_at_ms: raw.created_at_ms,
    })
}

fn safe_history_reason(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

struct PendingSnapshot {
    observed_through_sequence: i64,
    requests: Vec<AgentPendingRequestDraftV1>,
}

fn replay_page(value: &Value) -> Result<ReplayPage, ClaudeTimelineBridgeError> {
    let value = object(value, "replay_invalid")?;
    let events = value
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(|| ClaudeTimelineBridgeError::new("replay_invalid"))?
        .iter()
        .map(|event| {
            let event: ClaudeDch1ProviderEvent = serde_json::from_value(event.clone())
                .map_err(|_| ClaudeTimelineBridgeError::new("replay_event_invalid"))?;
            if event.sequence < 1 {
                return Err(ClaudeTimelineBridgeError::new("replay_event_invalid"));
            }
            Ok(event)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let gap = match value.get("gap") {
        None | Some(Value::Null) => None,
        Some(gap) => {
            let gap = object(gap, "replay_gap_invalid")?;
            let requested_after = integer(gap, "requestedAfter", "replay_gap_invalid")?;
            let dropped_through = integer(gap, "droppedThrough", "replay_gap_invalid")?;
            if requested_after < 0 || dropped_through <= requested_after {
                return Err(ClaudeTimelineBridgeError::new("replay_gap_invalid"));
            }
            Some((requested_after, dropped_through))
        }
    };
    let latest_sequence = integer(value, "latestSequence", "replay_invalid")?;
    let has_more = value
        .get("hasMore")
        .and_then(Value::as_bool)
        .ok_or_else(|| ClaudeTimelineBridgeError::new("replay_invalid"))?;
    Ok(ReplayPage {
        events,
        gap,
        has_more,
        latest_sequence,
    })
}

fn pending_requests(
    value: &Value,
) -> Result<Vec<AgentPendingRequestDraftV1>, ClaudeTimelineBridgeError> {
    value
        .as_array()
        .ok_or_else(|| ClaudeTimelineBridgeError::new("pending_snapshot_invalid"))?
        .iter()
        .map(pending_request)
        .collect()
}

fn pending_snapshot(value: &Value) -> Result<PendingSnapshot, ClaudeTimelineBridgeError> {
    let value = object(value, "pending_snapshot_invalid")?;
    let observed_through_sequence =
        integer(value, "observedThroughSequence", "pending_snapshot_invalid")?;
    if observed_through_sequence < 0 {
        return Err(ClaudeTimelineBridgeError::new("pending_snapshot_invalid"));
    }
    let requests = pending_requests(
        value
            .get("requests")
            .ok_or_else(|| ClaudeTimelineBridgeError::new("pending_snapshot_invalid"))?,
    )?;
    Ok(PendingSnapshot {
        observed_through_sequence,
        requests,
    })
}

fn pending_request(value: &Value) -> Result<AgentPendingRequestDraftV1, ClaudeTimelineBridgeError> {
    let request = object(value, "pending_request_invalid")?;
    let kind = match string(request, "kind", "pending_request_invalid")? {
        "permission" => AgentPendingRequestKindV1::Permission,
        "question" => AgentPendingRequestKindV1::Question,
        _ => {
            return Err(ClaudeTimelineBridgeError::new(
                "pending_request_kind_invalid",
            ));
        }
    };
    Ok(AgentPendingRequestDraftV1 {
        request_id: interaction_request_id(string(
            request,
            "requestId",
            "pending_request_invalid",
        )?)?,
        kind,
        turn_id: None,
        client_message_id: client_message_id(string(
            request,
            "clientMessageId",
            "pending_request_invalid",
        )?)?,
        payload: value.clone(),
        created_at_ms: 0,
    })
}

pub(crate) fn map_event(
    interaction_session_id: &AgentInteractionSessionIdV1,
    identity: &ClaudeDch1QueryIdentity,
    event: &ClaudeDch1ProviderEvent,
    observed_at_ms: i64,
) -> Result<AgentProviderEventCommitV1, ClaudeTimelineBridgeError> {
    let payload = object(&event.payload, "event_payload_invalid")?;
    let mut mutations = Vec::new();
    match event.kind.as_str() {
        // A launch is up from the first of two events: the SDK Host bound
        // the Query and it waits for input (`initialized`), or Claude reported
        // its `system:init` (`provider_session_initialized`). The real CLI
        // sends that init only after the first input, so a relaunched Query
        // would otherwise read as ended until something reached it, while a
        // launch whose bind an older backend committed without a start still
        // starts at its init. The store keeps one start per launch.
        "initialized" => mutations.push(start_session(identity, event, observed_at_ms)?),
        "user_message_accepted" => {
            let prompt = client_message_id(string(
                payload,
                "clientMessageId",
                "user_message_accepted_invalid",
            )?)?;
            mutations.push(AgentTimelineMutationV1::AcceptInput {
                client_message_id: prompt,
                accepted_at_ms: observed_at_ms,
            });
        }
        "provider_turn_result" => {}
        "provider_session_initialized" => {
            mutations.push(AgentTimelineMutationV1::EstablishProviderConversation {
                provider_conversation_ref: string(
                    payload,
                    "providerSessionId",
                    "provider_session_initialized_invalid",
                )?
                .into(),
                established_at_ms: observed_at_ms,
            });
            mutations.push(start_session(identity, event, observed_at_ms)?);
            mutations.push(provider_evidence(
                identity,
                event,
                None,
                None,
                observed_at_ms,
            )?);
        }
        "provider_user_message" => {
            // The provider records a prompt under the id the driver sent it
            // with. Holding that id lets a later provider history meet the
            // prompt in this timeline, also one that got no reply.
            let reason = "provider_user_message_invalid";
            let prompt = client_message_id(string(payload, "clientMessageId", reason)?)?;
            let recorded = provider_message_id(string(payload, "providerMessageId", reason)?)?;
            mutations.push(provider_evidence(
                identity,
                event,
                Some(prompt),
                Some(recorded),
                observed_at_ms,
            )?);
        }
        "provider_prompt_state" => {
            // Claude held a prompt of the running turn without taking it up,
            // or ended that hold. The row names the prompt by its client
            // message id, where a reader meets it on the prompt's own message.
            let reason = "provider_prompt_state_invalid";
            let prompt = client_message_id(string(payload, "clientMessageId", reason)?)?;
            let state: AgentPromptStateV1 =
                serde_json::from_value(payload.get("state").cloned().unwrap_or(Value::Null))
                    .map_err(|_| ClaudeTimelineBridgeError::new(reason))?;
            mutations.push(AgentTimelineMutationV1::Append {
                item: item(
                    identity,
                    event.sequence,
                    "prompt-state",
                    AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: "provider.claude".into(),
                        kind: AGENT_PROMPT_STATE_EVIDENCE_KIND_V1.into(),
                        value: json!({ "state": state }),
                    },
                    Some(prompt),
                    None,
                    observed_at_ms,
                )?,
            });
        }
        "assistant_delta" | "reasoning_delta" | "tool_input_delta" => {
            let provider_message_id = provider_message_id(string(
                payload,
                "providerMessageId",
                "message_delta_invalid",
            )?)?;
            let block_index = integer(payload, "blockIndex", "message_delta_invalid")?;
            if block_index < 0 {
                return Err(ClaudeTimelineBridgeError::new("message_delta_invalid"));
            }
            let text = string(payload, "text", "message_delta_invalid")?.to_owned();
            let text_kind = match event.kind.as_str() {
                "assistant_delta" => AgentTimelineTextKindV1::Assistant,
                "reasoning_delta" => AgentTimelineTextKindV1::Reasoning,
                _ => AgentTimelineTextKindV1::ToolInput,
            };
            let key = format!("{}:{block_index}:{}", provider_message_id, event.kind);
            mutations.push(AgentTimelineMutationV1::AppendText {
                fragment: AgentTimelineTextFragmentV1 {
                    stream_id: timeline_stream_id(identity, block_index, &key)?,
                    item_id: timeline_item_id(identity, &key)?,
                    kind: text_kind,
                    fragment: text,
                    turn_id: None,
                    client_message_id: None,
                    provider_message_id,
                    observed_at_ms,
                },
            });
        }
        "assistant_message_completed" => {
            let provider_message_id = provider_message_id(string(
                payload,
                "providerMessageId",
                "assistant_completed_invalid",
            )?)?;
            mutations.push(AgentTimelineMutationV1::FinishTextForProviderMessage {
                provider_message_id,
                finished_at_ms: observed_at_ms,
                recorded_answer: None,
            });
        }
        "tool_started" | "tool_result" => {
            let reason = if event.kind == "tool_started" {
                "tool_started_invalid"
            } else {
                "tool_result_invalid"
            };
            if payload.get("parentToolUseId") != Some(&Value::Null) {
                return Err(ClaudeTimelineBridgeError::new(reason));
            }
            let terminal = event.kind == "tool_result";
            let state = if !terminal {
                AgentTimelineToolStateV1::Running
            } else if payload
                .get("isError")
                .and_then(Value::as_bool)
                .ok_or_else(|| ClaudeTimelineBridgeError::new(reason))?
            {
                AgentTimelineToolStateV1::Failed
            } else {
                AgentTimelineToolStateV1::Completed
            };
            let input = payload
                .get("input")
                .cloned()
                .ok_or_else(|| ClaudeTimelineBridgeError::new(reason))?;
            let output = terminal
                .then(|| {
                    payload
                        .get("output")
                        .cloned()
                        .ok_or_else(|| ClaudeTimelineBridgeError::new(reason))
                })
                .transpose()?;
            let provider_message_id =
                provider_message_id(string(payload, "providerMessageId", reason)?)?;
            mutations.push(AgentTimelineMutationV1::Append {
                item: item(
                    identity,
                    event.sequence,
                    if terminal {
                        "tool-terminal"
                    } else {
                        "tool-running"
                    },
                    AgentTimelineItemBodyV1::Tool {
                        tool_call_id: string(payload, "toolCallId", reason)?.into(),
                        name: string(payload, "name", reason)?.into(),
                        state,
                        input: Some(input),
                        output,
                    },
                    None,
                    Some(provider_message_id),
                    observed_at_ms,
                )?,
            });
        }
        // Claude began a turn by itself: a background task it started
        // reported back, or a wakeup it scheduled fired. The turn runs under
        // the ID the SDK Host named it by, as a prompt's turn does, unless a
        // prompt's turn the store admitted first holds it (#2836).
        "turn_started" => {
            let turn = string(payload, "clientMessageId", "client_message_id_invalid")?;
            let mut started = item(
                identity,
                event.sequence,
                "turn-started",
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnStarted,
                    detail: None,
                },
                Some(client_message_id(turn)?),
                None,
                observed_at_ms,
            )?;
            started.turn_id = Some(
                AgentTurnIdV1::new(turn)
                    .map_err(|_| ClaudeTimelineBridgeError::new("client_message_id_invalid"))?,
            );
            mutations.push(AgentTimelineMutationV1::StartTurn { item: started });
        }
        // A turn ends under its client message ID. An SDK Host an earlier
        // build started, whose own turns had no start, ends one that fails
        // under the ID its driver named it by (#2790); 0.3.0 drops that kind.
        "turn_completed" | "turn_failed" | "provider_turn_failed" => {
            let failed = event.kind != "turn_completed";
            let client_message_id = client_message_id(if event.kind == "provider_turn_failed" {
                string(payload, "turnId", "provider_turn_failed_invalid")?
            } else {
                string(payload, "clientMessageId", "turn_terminal_invalid")?
            })?;
            // When the provider said its limit resets, that time stays in the
            // failed turn for backend recovery; the failure row is unchanged.
            if failed
                && let Some(resets_at_ms) = payload
                    .get("resetsAtMs")
                    .and_then(Value::as_i64)
                    .filter(|value| *value > 0)
            {
                mutations.push(AgentTimelineMutationV1::Append {
                    item: item(
                        identity,
                        event.sequence,
                        "usage-limit-reset",
                        AgentTimelineItemBodyV1::ProviderEvidence {
                            namespace: "provider.claude".into(),
                            kind: dure_app::AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1.into(),
                            value: json!({ "resetsAtMs": resets_at_ms }),
                        },
                        Some(client_message_id.clone()),
                        None,
                        observed_at_ms,
                    )?,
                });
            }
            // What Claude itself said stays with the failed turn, before its
            // failure: its class and status for readers that word the cause,
            // and its own words as the error row every reader shows.
            let (cause, words) = if failed {
                turn_failure_cause(payload)
            } else {
                (None, None)
            };
            if let Some(cause) = cause {
                mutations.push(AgentTimelineMutationV1::Append {
                    item: item(
                        identity,
                        event.sequence,
                        "turn-failure-cause",
                        cause.into_body("provider.claude"),
                        Some(client_message_id.clone()),
                        None,
                        observed_at_ms,
                    )?,
                });
            }
            if let Some(words) = words {
                mutations.push(AgentTimelineMutationV1::Append {
                    item: item(
                        identity,
                        event.sequence,
                        "turn-failure-words",
                        AgentTimelineItemBodyV1::Error {
                            code: dure_app::AGENT_PROVIDER_ERROR_CODE_V1.into(),
                            message: words,
                        },
                        Some(client_message_id.clone()),
                        None,
                        observed_at_ms,
                    )?,
                });
            }
            mutations.push(AgentTimelineMutationV1::Append {
                item: item(
                    identity,
                    event.sequence,
                    "turn-terminal",
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: if failed {
                            AgentTimelineLifecycleStateV1::TurnFailed
                        } else {
                            AgentTimelineLifecycleStateV1::TurnCompleted
                        },
                        // The host forwards the driver's classified reason as a
                        // token; anything outside the shared vocabulary is
                        // dropped rather than rendered as prose.
                        detail: if failed {
                            payload
                                .get("reason")
                                .and_then(Value::as_str)
                                .and_then(AgentTurnFailureReasonV1::from_token)
                                .map(|reason| reason.as_token().into())
                        } else {
                            None
                        },
                    },
                    Some(client_message_id),
                    None,
                    observed_at_ms,
                )?,
            });
        }
        "query_exited" => {
            // A close Dure asked for (a switch, an idle stop) is a clean end,
            // which says nothing to act on; any other end keeps its status
            // (#2790). An exit status closes the start of turns in the store
            // until a session start follows it, so a provider that records
            // its process exit writes its session start at every launch
            // (#3633).
            let closed = event.payload.get("reason").and_then(Value::as_str) == Some("closed");
            mutations.push(AgentTimelineMutationV1::Append {
                item: item(
                    identity,
                    event.sequence,
                    "query-exited",
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::SessionExited,
                        detail: (!closed).then(|| event.payload.to_string()),
                    },
                    None,
                    None,
                    observed_at_ms,
                )?,
            });
        }
        "conversation_summary" => {
            // Claude compacted the conversation: its summary stands where the
            // compaction happened, in the turn it happened in, and in place
            // of the prompt that asked for it ([`AgentConversationSummaryV1`]).
            let reason = "conversation_summary_invalid";
            let summary: AgentConversationSummaryV1 =
                serde_json::from_value(payload.get("summary").cloned().unwrap_or(Value::Null))
                    .map_err(|_| ClaudeTimelineBridgeError::new(reason))?;
            let prompt = match payload.get("clientMessageId") {
                None | Some(Value::Null) => None,
                Some(_) => Some(client_message_id(string(
                    payload,
                    "clientMessageId",
                    reason,
                )?)?),
            };
            mutations.push(AgentTimelineMutationV1::Append {
                item: item(
                    identity,
                    event.sequence,
                    "conversation-summary",
                    summary.into_body("provider.claude"),
                    prompt,
                    None,
                    observed_at_ms,
                )?,
            });
        }
        "interaction_requested" => {
            mutations.push(AgentTimelineMutationV1::PutPending {
                request: pending_request(&event.payload)?,
            });
        }
        "interaction_resolved" => {
            mutations.push(AgentTimelineMutationV1::ResolvePending {
                request_id: interaction_request_id(string(
                    payload,
                    "requestId",
                    "interaction_resolved_invalid",
                )?)?,
                outcome: event.payload.clone(),
                resolved_at_ms: observed_at_ms,
            });
        }
        "interaction_cancelled" => {
            mutations.push(AgentTimelineMutationV1::CancelPending {
                request_id: interaction_request_id(string(
                    payload,
                    "requestId",
                    "interaction_cancelled_invalid",
                )?)?,
                reason: string(payload, "reason", "interaction_cancelled_invalid")?.into(),
                canceled_at_ms: observed_at_ms,
            });
        }
        _ => mutations.push(provider_evidence(
            identity,
            event,
            None,
            None,
            observed_at_ms,
        )?),
    }
    Ok(AgentProviderEventCommitV1 {
        schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
        interaction_session_id: interaction_session_id.clone(),
        event: AgentProviderEventIdentityV1 {
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: identity.runtime_generation.clone(),
                provider_epoch: identity.query_epoch.clone(),
            },
            sequence: event.sequence,
        },
        source_fingerprint: format!("sha256:{}", digest(event)?),
        mutations,
        recorded_at_ms: observed_at_ms,
    })
}

/// The launch's session start, unless the conversation already reads as
/// running ([`AgentTimelineMutationV1::StartSession`]).
fn start_session(
    identity: &ClaudeDch1QueryIdentity,
    event: &ClaudeDch1ProviderEvent,
    observed_at_ms: i64,
) -> Result<AgentTimelineMutationV1, ClaudeTimelineBridgeError> {
    Ok(AgentTimelineMutationV1::StartSession {
        item: item(
            identity,
            event.sequence,
            "session-ready",
            AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::SessionReady,
                detail: None,
            },
            None,
            None,
            observed_at_ms,
        )?,
    })
}

/// An event kept as provider evidence, with the messages it concerns.
fn provider_evidence(
    identity: &ClaudeDch1QueryIdentity,
    event: &ClaudeDch1ProviderEvent,
    client_message_id: Option<AgentClientMessageIdV1>,
    provider_message_id: Option<AgentProviderMessageIdV1>,
    observed_at_ms: i64,
) -> Result<AgentTimelineMutationV1, ClaudeTimelineBridgeError> {
    Ok(AgentTimelineMutationV1::Append {
        item: item(
            identity,
            event.sequence,
            "provider-evidence",
            AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "provider.claude".into(),
                kind: event.kind.clone(),
                value: event.payload.clone(),
            },
            client_message_id,
            provider_message_id,
            observed_at_ms,
        )?,
    })
}

fn item(
    identity: &ClaudeDch1QueryIdentity,
    sequence: i64,
    suffix: &str,
    body: AgentTimelineItemBodyV1,
    client_message_id: Option<AgentClientMessageIdV1>,
    provider_message_id: Option<AgentProviderMessageIdV1>,
    created_at_ms: i64,
) -> Result<AgentTimelineItemDraftV1, ClaudeTimelineBridgeError> {
    Ok(AgentTimelineItemDraftV1 {
        item_id: timeline_item_id(identity, &format!("{sequence}:{suffix}"))?,
        turn_id: None,
        client_message_id,
        provider_message_id,
        body,
        created_at_ms,
    })
}

fn timeline_item_id(
    identity: &ClaudeDch1QueryIdentity,
    key: &str,
) -> Result<AgentTimelineItemIdV1, ClaudeTimelineBridgeError> {
    AgentTimelineItemIdV1::new(format!("{ITEM_ID_PREFIX}{}", digest(&(identity, key))?))
        .map_err(|_| ClaudeTimelineBridgeError::new("timeline_item_id_invalid"))
}

fn timeline_stream_id(
    identity: &ClaudeDch1QueryIdentity,
    block_index: i64,
    key: &str,
) -> Result<AgentTimelineStreamIdV1, ClaudeTimelineBridgeError> {
    AgentTimelineStreamIdV1::new(format!(
        "claude-stream-{block_index:010}-{}",
        digest(&(identity, key))?
    ))
    .map_err(|_| ClaudeTimelineBridgeError::new("timeline_stream_id_invalid"))
}

fn client_message_id(value: &str) -> Result<AgentClientMessageIdV1, ClaudeTimelineBridgeError> {
    AgentClientMessageIdV1::new(value)
        .map_err(|_| ClaudeTimelineBridgeError::new("client_message_id_invalid"))
}

fn provider_message_id(value: &str) -> Result<AgentProviderMessageIdV1, ClaudeTimelineBridgeError> {
    AgentProviderMessageIdV1::new(value)
        .map_err(|_| ClaudeTimelineBridgeError::new("provider_message_id_invalid"))
}

fn interaction_request_id(
    value: &str,
) -> Result<AgentInteractionRequestIdV1, ClaudeTimelineBridgeError> {
    AgentInteractionRequestIdV1::new(value)
        .map_err(|_| ClaudeTimelineBridgeError::new("interaction_request_id_invalid"))
}

fn object<'a>(
    value: &'a Value,
    reason: &'static str,
) -> Result<&'a Map<String, Value>, ClaudeTimelineBridgeError> {
    value
        .as_object()
        .ok_or_else(|| ClaudeTimelineBridgeError::new(reason))
}

/// The host bounds Claude's words to this; anything longer is not its words.
const MAX_FAILURE_WORDS_BYTES: usize = 4 * 1024;

/// Claude's own cause of a failed turn as the host forwarded it: the evidence
/// (its error class, the failed request's HTTP status and, when the
/// provider refused the model for the pinned Claude Code, the version it
/// required) and its words, or the bare class when it gave none. A malformed
/// part is dropped and never fails the turn's terminal, which is the fact the
/// timeline keeps.
fn turn_failure_cause(
    payload: &Map<String, Value>,
) -> (Option<AgentTurnFailureCauseV1>, Option<String>) {
    let Some(cause) = payload.get("cause").and_then(Value::as_object) else {
        return (None, None);
    };
    let error = cause.get("error").and_then(Value::as_str).filter(|class| {
        (1..=64).contains(&class.len())
            && class
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    });
    let status = cause
        .get("status")
        .and_then(Value::as_u64)
        .filter(|status| (100..=599).contains(status))
        .and_then(|status| u16::try_from(status).ok());
    let required_runtime_version = cause
        .get("requiredRuntimeVersion")
        .and_then(Value::as_str)
        .filter(|version| runtime_version(version));
    let words = cause
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|words| !words.is_empty() && words.len() <= MAX_FAILURE_WORDS_BYTES);
    let evidence = (error.is_some() || status.is_some()).then(|| AgentTurnFailureCauseV1 {
        error: error.map(str::to_owned),
        status,
        required_runtime_version: required_runtime_version.map(str::to_owned),
    });
    (evidence, words.or(error).map(str::to_owned))
}

/// A `major.minor.patch` version of at most a few digits per part.
fn runtime_version(version: &str) -> bool {
    let parts = version.split('.').collect::<Vec<_>>();
    parts.len() == 3
        && parts
            .iter()
            .all(|part| (1..=6).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()))
}

fn string<'a>(
    object: &'a Map<String, Value>,
    field: &str,
    reason: &'static str,
) -> Result<&'a str, ClaudeTimelineBridgeError> {
    object
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| ClaudeTimelineBridgeError::new(reason))
}

fn integer(
    object: &Map<String, Value>,
    field: &str,
    reason: &'static str,
) -> Result<i64, ClaudeTimelineBridgeError> {
    object
        .get(field)
        .and_then(Value::as_i64)
        .ok_or_else(|| ClaudeTimelineBridgeError::new(reason))
}

fn digest(value: &impl serde::Serialize) -> Result<String, ClaudeTimelineBridgeError> {
    let source = serde_json::to_vec(value)
        .map_err(|_| ClaudeTimelineBridgeError::new("source_not_serializable"))?;
    Ok(format!("{:x}", Sha256::digest(source)))
}

fn provider_error(error: ClaudeTimelineBridgeError) -> AgentProviderCommandErrorV1 {
    AgentProviderCommandErrorV1::new("claude_dch1", error.to_string())
}

/// A start the host never answered may have reached Claude too. Whoever sent
/// it decides whether to send it again, as for Codex and Pi (#4797).
fn start_error(error: ClaudeTimelineBridgeError) -> AgentProviderCommandErrorV1 {
    if error.unanswered {
        AgentProviderCommandErrorV1::new(
            dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE,
            dure_app::AGENT_INPUT_UNCONFIRMED_WORDS,
        )
    } else {
        provider_error(error)
    }
}

/// A steer the host never answered may have reached Claude
/// ([`steer_unanswered`]).
fn steer_error(error: ClaudeTimelineBridgeError) -> AgentProviderCommandErrorV1 {
    if error.unanswered {
        steer_unanswered("Claude")
    } else {
        provider_error(error)
    }
}

fn conversation_error(error: AgentConversationErrorV1) -> ClaudeTimelineBridgeError {
    ClaudeTimelineBridgeError::new(format!("conversation_{error}"))
}

fn now_ms() -> Result<i64, ClaudeTimelineBridgeError> {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ClaudeTimelineBridgeError::new("clock_invalid"))?;
    i64::try_from(duration.as_millis()).map_err(|_| ClaudeTimelineBridgeError::new("clock_invalid"))
}
