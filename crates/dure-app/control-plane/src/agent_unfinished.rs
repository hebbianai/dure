//! Notices when an Agent ended, stopped, or rested without finishing its work
//! (#4859). The backend is the one owner of both the reading and the person's
//! dismissal ("It's fine as it is").

mod git;

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use dure_app::{
    AGENT_UNFINISHED_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1, AgentGoalStatusV1,
    AgentGoalStore as _, AgentIdV1, AgentInteractionBindingV1, AgentRuntimeBindingAuthorityV1,
    AgentRuntimeCloseStateV1, AgentRuntimeSelectionV1, AgentRuntimeTransitionStateV1,
    AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1, AgentSpawnJournalStore as _,
    AgentSpawnWorktreePolicyV1, AgentTimelineItemBodyV1, AgentTimelineLifecycleStateV1,
    AgentTimelineMessageRoleV1, AgentTimelinePageV1, AgentUnfinishedCauseV1,
    AgentUnfinishedDismissalV1, AgentUnfinishedTriggerV1, AgentUnfinishedV1,
    AgentUnfinishedWorktreeV1, DomainStore as _, DomainStoreErrorV1,
    MAX_UNFINISHED_LAST_SENTENCE_BYTES_V1, PASSING_FAULT_DECIDED_WITHIN_MS, PullRequestStateV1,
    listed_pull_request_facts, valid_episode,
};
use dure_backend_client::local_stream::LocalStream;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::BufReader;

use crate::agent_change_feed::{self, AgentChangeTopic};
use crate::agent_conversation_outcome::{
    ConversationAttention, ConversationOutcome, OUTCOME_TAIL_ROWS, read_tail,
};
use crate::agent_final_response::turn::{
    Source as TurnSource, native_provider_supports_auto_reply,
};
use crate::agent_final_response::{AnswerSource, chat_answer, cut, terminal_source};
use crate::agent_recovery::{
    self,
    passing_fault::{self, FaultCallV1},
};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::hmux_session_inspection::{
    AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeState, HmuxSessionInspection,
};
use crate::host_pass::HostReading;
use crate::limit_stop::{chat_reading, terminal_reading};
use crate::{BackendDispatchError, BackendRequest, ServiceState, now_ms};

pub(crate) const LIST_OPERATION: &str = "agent_unfinished.list";
pub(crate) const DISMISS_OPERATION: &str = "agent_unfinished.dismiss";
pub const SUBSCRIBE_OPERATION: &str = "agent_unfinished.changes.subscribe";
pub(crate) const MAX_AGENTS: usize = 128;
pub(crate) const REST_AFTER_MS: i64 = 60 * 60 * 1_000;
const MAX_CACHED_AGENTS: usize = 2048;

/// Live terminal snapshots (from the shared Host pass), last-seen active turn
/// counts per terminal Agent, scheduled rest-crossing deadlines, and the change
/// announcement topic.
pub(crate) struct AgentUnfinished {
    changes: AgentChangeTopic,
    terminals: Mutex<BTreeMap<AgentIdV1, ObservedTerminal>>,
    /// Newest `(terminal_epoch, turn_completed_count)` observed for a native
    /// terminal Agent (preferring `turns > 0`); survives hibernation and
    /// account moves in process when no provider transcript is on disk.
    last_terminal_turn: Mutex<BTreeMap<AgentIdV1, (String, u64)>>,
    /// Wall-clock ms at which a quiet Chat or hibernated Agent crosses `REST_AFTER_MS`.
    rest_deadlines: Mutex<BTreeMap<AgentIdV1, i64>>,
}

#[derive(Clone, Debug)]
struct ObservedTerminal {
    epoch: String,
    exited: bool,
    runtime: Option<AgentRuntimeState>,
    since_ms: i64,
    announced: bool,
}

impl ObservedTerminal {
    fn same_state(&self, other: &Self) -> bool {
        self.epoch == other.epoch
            && self.exited == other.exited
            && match (&self.runtime, &other.runtime) {
                (Some(a), Some(b)) => {
                    a.lifecycle == b.lifecycle
                        && a.attention == b.attention
                        && a.attention_id() == b.attention_id()
                        && a.turn_completed_count() == b.turn_completed_count()
                        && (a.may_be_at_rest(&self.epoch) && !a.has_background_work())
                            == (b.may_be_at_rest(&other.epoch) && !b.has_background_work())
                }
                (None, None) => true,
                _ => false,
            }
    }

    fn is_exited(&self) -> bool {
        self.exited
            || self
                .runtime
                .as_ref()
                .is_some_and(|r| r.lifecycle == AgentRuntimeLifecycle::Exited)
    }

    fn is_at_rest(&self) -> bool {
        !self.exited
            && self
                .runtime
                .as_ref()
                .is_some_and(|r| r.may_be_at_rest(&self.epoch) && !r.has_background_work())
    }
}

impl AgentUnfinished {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            changes: AgentChangeTopic::new(
                "agent_unfinished.changes",
                "agent_unfinished_changes_request_invalid",
                "agent_unfinished_changes_closed",
            ),
            terminals: Mutex::default(),
            last_terminal_turn: Mutex::default(),
            rest_deadlines: Mutex::default(),
        })
    }

    pub(crate) fn runtime_changed(&self, agent_id: &AgentIdV1) {
        self.rest_deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(agent_id);
        self.changes.announce(agent_id);
    }

    /// Announces any quiet Chat or hibernated Agents whose 1 h rest deadline
    /// has passed. Called at the end of the shared 15 s Host pass (no extra loop).
    pub(crate) fn sweep_due_rests(&self) {
        let Ok(now) = now_ms() else {
            return;
        };
        let due: Vec<AgentIdV1> = {
            let mut map = self
                .rest_deadlines
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let due: Vec<_> = map
                .iter()
                .filter(|&(_, &at)| at <= now)
                .map(|(id, _)| id.clone())
                .collect();
            for id in &due {
                map.remove(id);
            }
            due
        };
        for id in &due {
            self.changes.announce(id);
        }
    }

    fn schedule_rest_deadline(&self, agent_id: &AgentIdV1, due_at_ms: i64) {
        let mut map = self
            .rest_deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if map.len() >= MAX_CACHED_AGENTS && !map.contains_key(agent_id) {
            return;
        }
        map.insert(agent_id.clone(), due_at_ms);
    }

    fn evict_agent(&self, agent_id: &AgentIdV1, drop_turn_history: bool) {
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(agent_id);
        if drop_turn_history {
            self.last_terminal_turn
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(agent_id);
        }
    }

    fn last_active_turn(&self, agent_id: &AgentIdV1) -> Option<(String, u64)> {
        self.last_terminal_turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(agent_id)
            .cloned()
    }

    pub(crate) fn observe_terminal(&self, reading: &HostReading) {
        if let Ok(now) = now_ms() {
            self.record_terminal_state(
                &reading.agent_id,
                reading.terminal_epoch(),
                &reading.runtime,
                now,
            );
        }
    }

    /// Feeds a direct `HmuxSessionInspection` (e.g. from child delivery) into
    /// the same single terminal cache, using Host semantic idle age when known.
    pub(crate) fn observe_inspection(
        &self,
        agent_id: &AgentIdV1,
        host: &HmuxSessionInspection,
        now: i64,
    ) {
        let exited = crate::run_links::terminal_exited(host);
        let runtime = host
            .agent_runtime_state
            .as_ref()
            .filter(|r| r.is_well_formed(&host.terminal_epoch))
            .cloned();
        if !exited && runtime.is_none() {
            return;
        }
        let idle_since = (!exited)
            .then(|| {
                host.semantic_idle_age()
                    .ok()
                    .and_then(|age| i64::try_from(age.as_millis()).ok())
                    .map(|age| now.saturating_sub(age))
            })
            .flatten();
        self.store_terminal(
            agent_id,
            &host.terminal_epoch,
            exited,
            runtime,
            idle_since,
            now,
        );
    }

    pub(crate) fn record_terminal_state(
        &self,
        agent_id: &AgentIdV1,
        epoch: &str,
        runtime: &AgentRuntimeState,
        now: i64,
    ) {
        if !runtime.is_well_formed(epoch) {
            return;
        }
        self.store_terminal(
            agent_id,
            epoch,
            runtime.lifecycle == AgentRuntimeLifecycle::Exited,
            Some(runtime.clone()),
            None,
            now,
        );
    }

    fn store_terminal(
        &self,
        agent_id: &AgentIdV1,
        epoch: &str,
        exited: bool,
        runtime: Option<AgentRuntimeState>,
        idle_since: Option<i64>,
        now: i64,
    ) {
        if let Some(turns) = runtime
            .as_ref()
            .map(AgentRuntimeState::turn_completed_count)
        {
            let mut last = self
                .last_terminal_turn
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if turns > 0 || !last.contains_key(agent_id) {
                if last.len() >= MAX_CACHED_AGENTS && !last.contains_key(agent_id) {
                    last.pop_first();
                }
                last.insert(agent_id.clone(), (epoch.to_owned(), turns));
            }
        }
        let initial_since = match &runtime {
            Some(r) if r.attention == AgentRuntimeAttention::Error => r
                .attention_since_unix_ms()
                .and_then(|ts| i64::try_from(ts).ok())
                .map_or(now, |ts| ts.min(now)),
            Some(r) if !exited && r.may_be_at_rest(epoch) && !r.has_background_work() => {
                idle_since.unwrap_or(now)
            }
            _ => now,
        };
        let next = ObservedTerminal {
            epoch: epoch.to_owned(),
            exited,
            runtime,
            since_ms: initial_since,
            announced: exited,
        };
        let mut terminals = self
            .terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let announce = match terminals.get_mut(agent_id) {
            Some(cur) if cur.same_state(&next) => {
                cur.runtime = next.runtime;
                if initial_since < cur.since_ms {
                    cur.since_ms = initial_since;
                }
                let wait = match cur.runtime.as_ref().map(|r| r.attention) {
                    Some(AgentRuntimeAttention::None) if cur.is_at_rest() => Some(REST_AFTER_MS),
                    Some(AgentRuntimeAttention::Error) => Some(PASSING_FAULT_DECIDED_WITHIN_MS),
                    _ => None,
                };
                if !cur.announced && wait.is_some_and(|w| now.saturating_sub(cur.since_ms) >= w) {
                    cur.announced = true;
                    true
                } else {
                    false
                }
            }
            prev => {
                let was_announced = prev.as_ref().is_some_and(|obs| obs.announced);
                let announced = next.is_exited();
                if terminals.len() >= MAX_CACHED_AGENTS && !terminals.contains_key(agent_id) {
                    terminals.pop_first();
                }
                terminals.insert(agent_id.clone(), next);
                was_announced || announced
            }
        };
        drop(terminals);
        if announce {
            self.changes.announce(agent_id);
        }
    }

    fn snapshot(&self, agent_id: &AgentIdV1, epoch: &str) -> Option<ObservedTerminal> {
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(agent_id)
            .filter(|obs| obs.epoch == epoch)
            .cloned()
    }

    #[cfg(test)]
    pub(crate) fn feed(&self) -> agent_change_feed::AgentChangeFeed {
        self.changes.feed_with_coalesce(std::time::Duration::ZERO)
    }

    #[cfg(test)]
    pub(crate) fn clear_memory_for_restart_test(&self) {
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.last_terminal_turn
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.rest_deadlines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
) -> io::Result<()> {
    agent_change_feed::handle_subscription(state, reader, request, |s| &s.agent_unfinished.changes)
        .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBodyV1 {
    schema_version: u16,
    agent_ids: Vec<AgentIdV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DismissBodyV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    episode: String,
}

fn unavailable() -> BackendDispatchError {
    BackendDispatchError::from("agent_unfinished_unavailable")
}

fn request_invalid() -> BackendDispatchError {
    BackendDispatchError::terminal("agent_unfinished_request_invalid")
}

pub(crate) async fn list(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: ListBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    let agent_ids: Vec<_> = body
        .agent_ids
        .into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if body.schema_version != AGENT_UNFINISHED_SCHEMA_VERSION_V1
        || agent_ids.is_empty()
        || agent_ids.len() > MAX_AGENTS
    {
        return Err(request_invalid());
    }
    let now = now_ms().map_err(|_| unavailable())?;
    let scheduled = state
        .store
        .scheduled_agents()
        .await
        .map_err(|_| unavailable())?;
    let dismissals: BTreeMap<_, _> = state
        .store
        .agent_unfinished_dismissals_of(&agent_ids)
        .await
        .map_err(|_| unavailable())?
        .into_iter()
        .map(|row| (row.agent_id, row.episode))
        .collect();
    let mut unfinished = Vec::new();
    for agent_id in &agent_ids {
        if scheduled.contains(agent_id) {
            continue;
        }
        let dismissed = dismissals.get(agent_id).map(String::as_str);
        if let Some(entry) = evaluate_with(state, agent_id, dismissed, None, now).await? {
            unfinished.push(entry);
        }
    }
    Ok(json!({ "schemaVersion": 1, "unfinished": unfinished }))
}

pub(crate) async fn dismiss(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: DismissBodyV1 =
        serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != AGENT_UNFINISHED_SCHEMA_VERSION_V1 || !valid_episode(&body.episode) {
        return Err(request_invalid());
    }
    let dismissal = AgentUnfinishedDismissalV1 {
        agent_id: body.agent_id,
        episode: body.episode,
        dismissed_at_ms: now_ms().map_err(|_| unavailable())?,
    };
    let (store, unfinished, write) = (
        Arc::clone(&state.store),
        Arc::clone(&state.agent_unfinished),
        dismissal.clone(),
    );
    let changed = tokio::spawn(async move {
        let changed = store.dismiss_agent_unfinished(&write).await?;
        if changed {
            unfinished.changes.announce(&write.agent_id);
        }
        Ok::<bool, DomainStoreErrorV1>(changed)
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|error| match error {
        DomainStoreErrorV1::NotFound { .. } => {
            BackendDispatchError::terminal("agent_unfinished_agent_not_found")
        }
        DomainStoreErrorV1::InvalidRecord { .. } => request_invalid(),
        _ => unavailable(),
    })?;
    Ok(json!({ "schemaVersion": 1, "dismissal": dismissal, "changed": changed }))
}

pub(crate) async fn evaluate(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    host: Option<&HmuxSessionInspection>,
    now: i64,
) -> Result<Option<AgentUnfinishedV1>, BackendDispatchError> {
    if let Some(host) = host {
        state
            .agent_unfinished
            .observe_inspection(agent_id, host, now);
    }
    if state
        .store
        .scheduled_spawn_for_agent(agent_id)
        .await
        .map_err(|_| unavailable())?
        .is_some()
    {
        return Ok(None);
    }
    let dismissal = state
        .store
        .agent_unfinished_dismissal(agent_id)
        .await
        .map_err(|_| unavailable())?;
    evaluate_with(
        state,
        agent_id,
        dismissal.as_ref().map(|r| r.episode.as_str()),
        host,
        now,
    )
    .await
}

/// Uncommitted or unpushed work left in `agent_id`'s dedicated worktree (when
/// its spawn succeeded and no PR merged). Enriches existing parent notices in place.
pub(crate) async fn worktree_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Option<AgentUnfinishedWorktreeV1> {
    let receipt = state
        .store
        .agent_spawn_receipt_by_agent_id(agent_id)
        .await
        .ok()
        .flatten()?;
    if receipt.state != AgentSpawnJournalStateV1::Succeeded
        || has_merged_pr(state, agent_id).await.unwrap_or(true)
    {
        return None;
    }
    inspect_dedicated_worktree(state, &receipt).await
}

/// True when `dismissed` already covers `episode`. For a terminal without a
/// readable provider transcript, a post-restart hibernated/moved fallback
/// `rest:term:<epoch>` matches a dismissal `rest:term:<epoch>:<turns>` recorded
/// before hibernation/restart because no new turn could have run on `<epoch>`.
pub(crate) fn episode_matches_dismissal(dismissed: &str, episode: &str) -> bool {
    if dismissed == episode {
        return true;
    }
    if episode.starts_with("rest:term:")
        && episode.matches(':').count() == 2
        && dismissed
            .strip_prefix(episode)
            .is_some_and(|rest| rest.starts_with(':'))
    {
        return true;
    }
    false
}

/// True when `episode` is the post-restart terminal fallback without `:turns`
/// (only emitted when no provider transcript is readable and memory was cleared).
pub(crate) fn is_fallback_rest_episode(episode: &str) -> bool {
    episode.starts_with("rest:term:") && episode.matches(':').count() == 2
}

enum AnswerRef {
    Ready(AnswerSource),
    Chat(Box<AgentInteractionBindingV1>),
}

struct Candidate {
    episode: String,
    trigger: AgentUnfinishedTriggerV1,
    cause: Option<AgentUnfinishedCauseV1>,
    observed_at_ms: i64,
    answer: Option<AnswerRef>,
}

async fn evaluate_with(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    dismissed: Option<&str>,
    host: Option<&HmuxSessionInspection>,
    now: i64,
) -> Result<Option<AgentUnfinishedV1>, BackendDispatchError> {
    let observed = read_from(&state.store, agent_id)
        .await
        .map_err(|_| unavailable())?;
    if matches!(observed, AgentRuntimeObservedV1::Unmanaged) || observed.is_removed() {
        state.agent_unfinished.evict_agent(agent_id, true);
        return Ok(None);
    }
    if matches!(observed, AgentRuntimeObservedV1::Closed { .. })
        || matches!(
            &observed,
            AgentRuntimeObservedV1::Stable { authority, .. }
                if matches!(
                    authority.as_ref(),
                    AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. }
                )
        )
    {
        state.agent_unfinished.evict_agent(agent_id, false);
    }
    // Centralized exclusions across all runtime states (Stable, Transitioning, Closed).
    if state
        .store
        .agent_goal(agent_id)
        .await
        .map_err(|_| unavailable())?
        .is_some_and(|goal| goal.status == AgentGoalStatusV1::Active)
    {
        return Ok(None);
    }
    let receipt = state
        .store
        .agent_spawn_receipt_by_agent_id(agent_id)
        .await
        .map_err(|_| unavailable())?;
    if receipt
        .as_ref()
        .is_some_and(|r| r.state != AgentSpawnJournalStateV1::Succeeded)
    {
        return Ok(None);
    }
    let Some(cand) =
        classify_runtime(state, agent_id, observed, receipt.as_ref(), host, now).await?
    else {
        return Ok(None);
    };
    if dismissed.is_some_and(|d| episode_matches_dismissal(d, &cand.episode))
        || has_merged_pr(state, agent_id).await?
    {
        return Ok(None);
    }
    let worktree = match receipt.as_ref() {
        Some(receipt) => inspect_dedicated_worktree(state, receipt).await,
        None => None,
    };
    let qualifies = match cand.trigger {
        AgentUnfinishedTriggerV1::Stopped => worktree.is_some(),
        AgentUnfinishedTriggerV1::Ended | AgentUnfinishedTriggerV1::Rested => {
            cand.cause.is_some() || worktree.is_some()
        }
    };
    if !qualifies {
        return Ok(None);
    }
    let last_sentence = match cand.answer {
        Some(AnswerRef::Ready(source)) => {
            source.read(state).await.as_deref().and_then(last_sentence)
        }
        Some(AnswerRef::Chat(binding)) => read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS)
            .await
            .ok()
            .flatten()
            .and_then(|page| chat_tail_text(&page))
            .as_deref()
            .and_then(last_sentence),
        None => None,
    };
    Ok(Some(AgentUnfinishedV1 {
        agent_id: agent_id.clone(),
        episode: cand.episode,
        trigger: cand.trigger,
        cause: cand.cause,
        worktree,
        last_sentence,
        observed_at_ms: cand.observed_at_ms,
    }))
}

async fn classify_runtime(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    observed: AgentRuntimeObservedV1,
    receipt: Option<&AgentSpawnJournalReceiptV1>,
    host: Option<&HmuxSessionInspection>,
    now: i64,
) -> Result<Option<Candidate>, BackendDispatchError> {
    let has_spawn_prompt = receipt.is_some_and(|r| r.plan.request.prompt_digest.is_some());
    let resumed_conversation = receipt.is_some_and(|r| {
        r.plan
            .request
            .provider_conversation_ref
            .as_option()
            .is_some()
    });
    match observed {
        AgentRuntimeObservedV1::Unmanaged => Ok(None),
        AgentRuntimeObservedV1::Closed { close, owner } => {
            let dedicated = matches!(
                receipt.map(|r| &r.plan.request.worktree),
                Some(AgentSpawnWorktreePolicyV1::Dedicated { .. })
            );
            if close.state != AgentRuntimeCloseStateV1::Stopped
                || !owner.admits_successor()
                || !dedicated
            {
                return Ok(None);
            }
            let answer = answer_ref(&close.intent.source, &close.intent.source_authority, None);
            Ok(Some(Candidate {
                episode: format!("stopped:{}", close.intent.operation_id.as_str()),
                trigger: AgentUnfinishedTriggerV1::Stopped,
                cause: None,
                observed_at_ms: close.updated_at_ms,
                answer,
            }))
        }
        AgentRuntimeObservedV1::Transitioning {
            transition,
            source_close,
        } => {
            let (op, rev) = (
                transition.intent.operation_id.as_str(),
                transition.journal_revision,
            );
            if transition.state == AgentRuntimeTransitionStateV1::RepairRequired {
                let answer = answer_ref(
                    &transition.intent.source,
                    &transition.intent.source_authority,
                    None,
                );
                return Ok(Some(Candidate {
                    episode: format!("repair:{op}:{rev}"),
                    trigger: AgentUnfinishedTriggerV1::Ended,
                    cause: Some(AgentUnfinishedCauseV1::CutOff),
                    observed_at_ms: transition.updated_at_ms,
                    answer,
                }));
            }
            if source_close.is_some() || !transition.is_resting() {
                return Ok(None);
            }
            if now.saturating_sub(transition.updated_at_ms) < REST_AFTER_MS {
                state
                    .agent_unfinished
                    .schedule_rest_deadline(agent_id, transition.updated_at_ms + REST_AFTER_MS);
                return Ok(None);
            }
            let dormant_page = match transition.dormant_conversation() {
                Some(binding) => read_tail(&state.store, binding, OUTCOME_TAIL_ROWS)
                    .await
                    .map_err(|_| unavailable())?,
                None => None,
            };
            if let Some(page) = &dormant_page
                && (!page.pending_requests.is_empty() || chat_repairing(page, now))
            {
                return Ok(None);
            }
            let (episode, cause, answer) = if let Some(page) = &dormant_page {
                let summary = state
                    .store
                    .agent_chat_turn_summary(&page.binding.interaction_session_id)
                    .await
                    .map_err(|_| unavailable())?;
                let episode = chat_rest_episode(&summary);
                let cause = if transition.resting_failure().is_some() {
                    if agent_recovery::holds_turn(state, agent_id)
                        .await
                        .unwrap_or(true)
                    {
                        return Ok(None);
                    }
                    Some(AgentUnfinishedCauseV1::Error)
                } else {
                    chat_quiet_cause(
                        page,
                        &summary,
                        &transition.intent.source,
                        has_spawn_prompt,
                        resumed_conversation,
                    )
                };
                let answer = chat_tail_text(page)
                    .map(AnswerSource::Timeline)
                    .map(AnswerRef::Ready);
                (episode, cause, answer)
            } else {
                // Hibernated native terminal: compute the exact same turn-tied
                // rest episode as before hibernation so dismissals and parent
                // notices never reset across rest -> hibernate.
                let cause = if transition.resting_failure().is_some() {
                    if agent_recovery::holds_turn(state, agent_id)
                        .await
                        .unwrap_or(true)
                    {
                        return Ok(None);
                    }
                    Some(AgentUnfinishedCauseV1::Error)
                } else {
                    None
                };
                let episode = match &transition.intent.source_authority {
                    AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                        terminal_rest_episode(
                            state,
                            agent_id,
                            &transition.intent.source,
                            authority,
                            None,
                            None,
                        )
                        .await?
                        .0
                    }
                    AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                        let summary = state
                            .store
                            .agent_chat_turn_summary(&binding.interaction_session_id)
                            .await
                            .map_err(|_| unavailable())?;
                        chat_rest_episode(&summary)
                    }
                };
                let answer = answer_ref(
                    &transition.intent.source,
                    &transition.intent.source_authority,
                    None,
                );
                (episode, cause, answer)
            };
            Ok(Some(Candidate {
                episode,
                trigger: AgentUnfinishedTriggerV1::Rested,
                cause,
                observed_at_ms: transition.updated_at_ms,
                answer,
            }))
        }
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => match *authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                classify_chat(
                    state,
                    agent_id,
                    &selection,
                    binding,
                    has_spawn_prompt,
                    resumed_conversation,
                    now,
                )
                .await
            }
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                classify_terminal(
                    state,
                    agent_id,
                    *selection,
                    authority,
                    host,
                    has_spawn_prompt,
                    resumed_conversation,
                    now,
                )
                .await
            }
        },
    }
}

fn chat_repairing(page: &AgentTimelinePageV1, now: i64) -> bool {
    page.latest_failure
        .as_ref()
        .and_then(|f| f.held_until_ms)
        .is_some_and(|until| now < until)
}

fn chat_rest_episode(summary: &dure_app_sqlite::AgentChatTurnSummaryV1) -> String {
    format!(
        "rest:chat:{}",
        summary.latest_turn_item_id.as_deref().unwrap_or("0")
    )
}

async fn classify_chat(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: &AgentRuntimeSelectionV1,
    binding: AgentInteractionBindingV1,
    has_spawn_prompt: bool,
    resumed_conversation: bool,
    now: i64,
) -> Result<Option<Candidate>, BackendDispatchError> {
    let Some(page) = read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS)
        .await
        .map_err(|_| unavailable())?
    else {
        return Ok(None);
    };
    if !page.pending_requests.is_empty() || chat_repairing(&page, now) {
        return Ok(None);
    }
    let outcome = ConversationOutcome::read(&page, &state.agent_conversation_runtimes);
    if outcome.activity.person_wait.is_some() {
        return Ok(None);
    }
    let answer = chat_answer(&outcome)
        .or_else(|| chat_tail_text(&page).map(AnswerSource::Timeline))
        .map(AnswerRef::Ready);
    let sid = binding.interaction_session_id.as_str();
    let (episode, trigger, cause, observed_at_ms) = if let Some((id, _)) = &outcome.client_exit {
        (
            format!("chat-lost:{sid}:{}", id.as_str()),
            AgentUnfinishedTriggerV1::Ended,
            Some(AgentUnfinishedCauseV1::CutOff),
            outcome.activity.last_activity_ms,
        )
    } else if let Some(exit) = outcome.exit_to_report() {
        let cause = if outcome.activity.attention == ConversationAttention::Error {
            if chat_error_settling(
                state,
                agent_id,
                &page,
                outcome.activity.last_activity_ms,
                now,
            )
            .await
            {
                return Ok(None);
            }
            Some(AgentUnfinishedCauseV1::Error)
        } else if page.active_turn.is_some() {
            Some(AgentUnfinishedCauseV1::CutOff)
        } else {
            let summary = state
                .store
                .agent_chat_turn_summary(&page.binding.interaction_session_id)
                .await
                .map_err(|_| unavailable())?;
            chat_quiet_cause(
                &page,
                &summary,
                selection,
                has_spawn_prompt,
                resumed_conversation,
            )
        };
        (
            format!("chat-exit:{sid}:{}", exit.as_str()),
            AgentUnfinishedTriggerV1::Ended,
            cause,
            outcome.activity.last_activity_ms,
        )
    } else if outcome.activity.working || !outcome.activity.quiescent {
        return Ok(None);
    } else if outcome.activity.attention == ConversationAttention::Error {
        let fail_at = page
            .latest_failure
            .as_ref()
            .map_or(outcome.activity.last_activity_ms, |f| f.created_at_ms);
        if chat_error_settling(state, agent_id, &page, fail_at, now).await {
            return Ok(None);
        }
        let fail_id = outcome
            .latest_failure
            .as_ref()
            .map_or("err", |id| id.as_str());
        (
            format!("chat-fail:{sid}:{fail_id}"),
            AgentUnfinishedTriggerV1::Ended,
            Some(AgentUnfinishedCauseV1::Error),
            fail_at,
        )
    } else {
        if now.saturating_sub(outcome.activity.last_activity_ms) < REST_AFTER_MS {
            state.agent_unfinished.schedule_rest_deadline(
                agent_id,
                outcome.activity.last_activity_ms + REST_AFTER_MS,
            );
            return Ok(None);
        }
        let summary = state
            .store
            .agent_chat_turn_summary(&page.binding.interaction_session_id)
            .await
            .map_err(|_| unavailable())?;
        let cause = chat_quiet_cause(
            &page,
            &summary,
            selection,
            has_spawn_prompt,
            resumed_conversation,
        );
        (
            chat_rest_episode(&summary),
            AgentUnfinishedTriggerV1::Rested,
            cause,
            outcome.activity.last_activity_ms,
        )
    };
    Ok(Some(Candidate {
        episode,
        trigger,
        cause,
        observed_at_ms,
        answer,
    }))
}

#[allow(clippy::too_many_arguments)]
async fn classify_terminal(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: AgentRuntimeSelectionV1,
    authority: AgentCheckpointBindingAuthorityV1,
    host: Option<&HmuxSessionInspection>,
    has_spawn_prompt: bool,
    resumed_conversation: bool,
    now: i64,
) -> Result<Option<Candidate>, BackendDispatchError> {
    let epoch = authority.terminal_epoch.as_str();
    let host = host.filter(|h| h.terminal_epoch == epoch);
    let cached = state.agent_unfinished.snapshot(agent_id, epoch);
    if state.host_absences.archives(&authority) {
        let cause = match cached.as_ref().and_then(|obs| obs.runtime.as_ref()) {
            Some(runtime) if runtime.attention == AgentRuntimeAttention::Error => {
                Some(AgentUnfinishedCauseV1::Error)
            }
            Some(runtime) if runtime.turn_completed_count() == 0 => {
                let (_, had_prior_turn) =
                    terminal_rest_episode(state, agent_id, &selection, &authority, Some(0), host)
                        .await?;
                terminal_no_completed_turn(
                    &selection,
                    &authority,
                    has_spawn_prompt,
                    resumed_conversation,
                    had_prior_turn,
                )
            }
            _ => None,
        };
        let observed_at_ms = cached.map_or(selection.updated_at_ms, |obs| obs.since_ms);
        return Ok(Some(Candidate {
            episode: format!("term-gone:{epoch}"),
            trigger: AgentUnfinishedTriggerV1::Ended,
            cause,
            observed_at_ms,
            answer: terminal_source(&selection, &authority, None).map(AnswerRef::Ready),
        }));
    }
    let Some(obs) = cached else {
        return Ok(None);
    };
    let (episode, trigger, cause) = if obs.is_exited() {
        let cause = match obs.runtime.as_ref() {
            Some(runtime) if runtime.attention == AgentRuntimeAttention::Error => {
                Some(AgentUnfinishedCauseV1::Error)
            }
            Some(runtime) if runtime.turn_completed_count() == 0 => {
                let (_, had_prior_turn) =
                    terminal_rest_episode(state, agent_id, &selection, &authority, Some(0), host)
                        .await?;
                terminal_no_completed_turn(
                    &selection,
                    &authority,
                    has_spawn_prompt,
                    resumed_conversation,
                    had_prior_turn,
                )
            }
            _ => None,
        };
        (
            format!("term-exit:{epoch}"),
            AgentUnfinishedTriggerV1::Ended,
            cause,
        )
    } else if let Some(runtime) = &obs.runtime
        && runtime.attention == AgentRuntimeAttention::Error
    {
        if terminal_error_held(state, &selection, epoch, runtime, obs.since_ms, now).await {
            return Ok(None);
        }
        let att = runtime.attention_id().unwrap_or("err");
        (
            format!("term-err:{epoch}:{}:{att}", runtime.turn_completed_count()),
            AgentUnfinishedTriggerV1::Ended,
            Some(AgentUnfinishedCauseV1::Error),
        )
    } else if let Some(runtime) = &obs.runtime
        && obs.is_at_rest()
        && runtime.attention == AgentRuntimeAttention::None
    {
        if now.saturating_sub(obs.since_ms) < REST_AFTER_MS {
            return Ok(None);
        }
        let turns = runtime.turn_completed_count();
        let (episode, had_prior_turn) =
            terminal_rest_episode(state, agent_id, &selection, &authority, Some(turns), host)
                .await?;
        let cause = (turns == 0)
            .then(|| {
                terminal_no_completed_turn(
                    &selection,
                    &authority,
                    has_spawn_prompt,
                    resumed_conversation,
                    had_prior_turn,
                )
            })
            .flatten();
        (episode, AgentUnfinishedTriggerV1::Rested, cause)
    } else {
        return Ok(None);
    };
    Ok(Some(Candidate {
        episode,
        trigger,
        cause,
        observed_at_ms: obs.since_ms,
        answer: terminal_source(&selection, &authority, host).map(AnswerRef::Ready),
    }))
}

fn terminal_no_completed_turn(
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    has_spawn_prompt: bool,
    resumed_conversation: bool,
    had_prior_turn: bool,
) -> Option<AgentUnfinishedCauseV1> {
    let is_fresh_host = selection.revision <= 1
        && authority.binding.binding_generation <= 1
        && !resumed_conversation
        && !had_prior_turn;
    (has_spawn_prompt && is_fresh_host).then_some(AgentUnfinishedCauseV1::NoCompletedTurn)
}

/// Computes a turn-tied rest episode for a native terminal Agent so that
/// resting, hibernating, and moving/resuming without a new turn share one
/// episode, and returns whether a completed turn is known from history or a
/// prior Host generation (#4859).
async fn terminal_rest_episode(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    live_turns: Option<u64>,
    host: Option<&HmuxSessionInspection>,
) -> Result<(String, bool), BackendDispatchError> {
    let epoch = authority.terminal_epoch.as_str();
    // 1. Prefer the provider transcript's newest completed turn key when
    //    readable: identical across Hosts, hibernation, moves, and restarts.
    if native_provider_supports_auto_reply(selection.provider_id.as_str())
        && let Some(AnswerSource::Native { conversation, .. }) =
            terminal_source(selection, authority, host)
        && let Ok(history) = (TurnSource::Native {
            selection: Box::new(selection.clone()),
            conversation,
        })
        .read(state, None, i64::MAX)
        .await
        && let Some(turn) = history.turns.last()
    {
        let digest: String = Sha256::digest(turn.key.as_bytes())[..16]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        return Ok((format!("rest:turn:{digest}"), true));
    }
    // 2. Live Host with completed turns on this generation.
    if let Some(turns) = live_turns.filter(|&t| t > 0) {
        return Ok((format!("rest:term:{epoch}:{turns}"), true));
    }
    // 3. In-process memory of the last observed turn (survives rest -> hibernate
    //    and rest -> account move even without a transcript on disk).
    if let Some((prev_epoch, prev_turns)) = state.agent_unfinished.last_active_turn(agent_id) {
        return Ok((
            format!("rest:term:{prev_epoch}:{prev_turns}"),
            prev_turns > 0,
        ));
    }
    // 4. Live Host with 0 turns after a restart: trace committed transitions
    //    backwards to the originating native terminal epoch.
    if live_turns == Some(0) {
        if let Some(origin) = state
            .store
            .terminal_origin_epoch(agent_id, epoch)
            .await
            .map_err(|_| unavailable())?
        {
            return Ok((format!("rest:term:{origin}"), true));
        }
        return Ok((format!("rest:term:{epoch}:0"), false));
    }
    // 5. Hibernated (`live_turns == None`) after restart with no transcript:
    //    `rest:term:<epoch>` matches any pre-hibernation `rest:term:<epoch>:<turns>`.
    Ok((format!("rest:term:{epoch}"), false))
}

/// Structural cause for a quiet Chat conversation. `NoCompletedTurn` applies
/// ONLY when Dure holds complete history on the initial runtime, a first
/// message was actually given, and no turn ever finished across any epoch.
fn chat_quiet_cause(
    page: &AgentTimelinePageV1,
    summary: &dure_app_sqlite::AgentChatTurnSummaryV1,
    selection: &AgentRuntimeSelectionV1,
    has_spawn_prompt: bool,
    resumed_conversation: bool,
) -> Option<AgentUnfinishedCauseV1> {
    let canceled = page
        .rows
        .iter()
        .rev()
        .find_map(|row| match &row.item.body {
            AgentTimelineItemBodyV1::Lifecycle { state, .. } => match state {
                AgentTimelineLifecycleStateV1::TurnCanceled => Some(true),
                AgentTimelineLifecycleStateV1::TurnCompleted
                | AgentTimelineLifecycleStateV1::TurnFailed
                | AgentTimelineLifecycleStateV1::TurnStarted => Some(false),
                _ => None,
            },
            _ => None,
        })
        .unwrap_or(false);
    if canceled {
        return Some(AgentUnfinishedCauseV1::CutOff);
    }
    if summary.has_completed_turn
        || !page.binding.history_complete
        || selection.revision > 1
        || resumed_conversation
    {
        return None;
    }
    (summary.has_user_input || has_spawn_prompt).then_some(AgentUnfinishedCauseV1::NoCompletedTurn)
}

async fn chat_error_settling(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    page: &AgentTimelinePageV1,
    since_ms: i64,
    now: i64,
) -> bool {
    if agent_recovery::holds_turn(state, agent_id)
        .await
        .unwrap_or(true)
    {
        return true;
    }
    match chat_reading(state, page, now).await {
        Ok(Some(reading)) => reading.stop.is_settling(since_ms, now),
        Ok(None) => false,
        Err(_) => true,
    }
}

async fn terminal_error_held(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    epoch: &str,
    runtime: &AgentRuntimeState,
    since_ms: i64,
    now: i64,
) -> bool {
    let agent_id = &selection.agent_id;
    let age_ms = u64::try_from(now.saturating_sub(since_ms).max(0)).unwrap_or(0);
    if let Some(attention_id) = runtime.attention_id()
        && !matches!(
            passing_fault::calls_person(state, agent_id, epoch, attention_id, age_ms, now).await,
            Ok(FaultCallV1::Now)
        )
    {
        return true;
    }
    if agent_recovery::holds_turn(state, agent_id)
        .await
        .unwrap_or(true)
    {
        return true;
    }
    match terminal_reading(state, selection, epoch, runtime, now).await {
        Ok(Some(reading)) => reading.stop.is_settling(since_ms, now),
        Ok(None) => false,
        Err(_) => true,
    }
}

async fn inspect_dedicated_worktree(
    state: &ServiceState,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Option<AgentUnfinishedWorktreeV1> {
    let AgentSpawnWorktreePolicyV1::Dedicated {
        base_commit_sha, ..
    } = &receipt.plan.request.worktree
    else {
        return None;
    };
    let workspace = state
        .store
        .workspace(&receipt.plan.workspace_id)
        .await
        .ok()
        .flatten()?;
    git::inspect_worktree(
        PathBuf::from(workspace.root_path),
        Some(base_commit_sha.clone()),
    )
    .await
}

async fn has_merged_pr(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<bool, BackendDispatchError> {
    let events = state
        .store
        .pull_request_events_of_agent(agent_id)
        .await
        .map_err(|_| unavailable())?;
    let facts = listed_pull_request_facts(&events, |s| &s.agent_id == agent_id);
    Ok(facts.iter().any(|f| f.state == PullRequestStateV1::Merged)
        && !facts.iter().any(|f| {
            matches!(
                f.state,
                PullRequestStateV1::Opened | PullRequestStateV1::Reopened
            )
        }))
}

fn answer_ref(
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
    host: Option<&HmuxSessionInspection>,
) -> Option<AnswerRef> {
    match authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            terminal_source(selection, authority, host).map(AnswerRef::Ready)
        }
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            Some(AnswerRef::Chat(Box::new(binding.clone())))
        }
    }
}

fn chat_tail_text(page: &AgentTimelinePageV1) -> Option<String> {
    page.rows.iter().rev().find_map(|row| match &row.item.body {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            markdown,
        } if !markdown.trim().is_empty() => Some(markdown.clone()),
        _ => None,
    })
}

/// Extracts a bounded, single-line last sentence from an Agent's message.
pub(crate) fn last_sentence(text: &str) -> Option<String> {
    let (mut in_fence, mut prose, mut fallback) = (false, None, None);
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        fallback = Some(line);
        if !in_fence {
            prose = Some(line);
        }
    }
    let collapsed = prose
        .or(fallback)?
        .trim_start_matches(['>', '#', '-', '*', ' '])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let sentence = collapsed
        .char_indices()
        .filter_map(|(i, ch)| {
            let next = i + ch.len_utf8();
            let boundary = match ch {
                '.' | '!' | '?' => collapsed
                    .as_bytes()
                    .get(next)
                    .is_some_and(u8::is_ascii_whitespace),
                '。' | '！' | '？' => true,
                _ => false,
            };
            let tail = boundary.then(|| collapsed[next..].trim_start())?;
            (tail.chars().count() >= 4).then_some(tail)
        })
        .next_back()
        .unwrap_or(&collapsed);
    let (shown, truncated) = cut(
        sentence,
        MAX_UNFINISHED_LAST_SENTENCE_BYTES_V1 - '…'.len_utf8(),
    );
    Some(if truncated {
        format!("{}…", shown.trim_end())
    } else {
        sentence.to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_sentence_strips_fences_picks_final_sentence_and_bounds_utf8() {
        let text = "First sentence here. Second sentence explains what blocked.\n\n```rust\nlet x = 1;\n```\n";
        assert_eq!(
            last_sentence(text).as_deref(),
            Some("Second sentence explains what blocked.")
        );
        assert_eq!(
            last_sentence("- Blocked on missing credentials. Need approval to proceed.").as_deref(),
            Some("Need approval to proceed.")
        );
        assert_eq!(last_sentence("   \n\n  "), None);
        let bounded = last_sentence(&"한".repeat(100)).unwrap();
        assert!(bounded.len() <= MAX_UNFINISHED_LAST_SENTENCE_BYTES_V1);
        assert!(bounded.ends_with('…'));
    }

    #[test]
    fn fallback_rest_episode_matches_pre_hibernation_dismissal() {
        assert!(episode_matches_dismissal(
            "rest:term:ep1:2",
            "rest:term:ep1:2"
        ));
        assert!(episode_matches_dismissal(
            "rest:term:ep1:2",
            "rest:term:ep1"
        ));
        assert!(!episode_matches_dismissal(
            "rest:term:ep1:2",
            "rest:term:ep1:3"
        ));
        assert!(!episode_matches_dismissal(
            "rest:term:ep1:2",
            "rest:term:ep2"
        ));
        assert!(!episode_matches_dismissal(
            "rest:term:ep10:1",
            "rest:term:ep1"
        ));
    }
}
