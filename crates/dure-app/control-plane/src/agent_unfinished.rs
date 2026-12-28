//! Notices when an Agent ended, stopped, or rested without finishing its work
//! (#4859). The backend is the one owner of both the reading and the person's
//! dismissal ("It's fine as it is").

mod git;

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use dure_app::{
    AGENT_UNFINISHED_SCHEMA_VERSION_V1, AgentIdV1, AgentInteractionBindingV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeCloseStateV1, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionStateV1, AgentSpawnJournalReceiptV1, AgentSpawnJournalStateV1,
    AgentSpawnJournalStore as _, AgentSpawnWorktreePolicyV1, AgentTimelineItemBodyV1,
    AgentTimelineLifecycleStateV1, AgentTimelineMessageRoleV1, AgentTimelinePageV1,
    AgentUnfinishedCauseV1, AgentUnfinishedDismissalV1, AgentUnfinishedTriggerV1,
    AgentUnfinishedV1, AgentUnfinishedWorktreeV1, DomainStore as _, DomainStoreErrorV1,
    MAX_UNFINISHED_LAST_SENTENCE_BYTES_V1, PASSING_FAULT_DECIDED_WITHIN_MS, PullRequestStateV1,
    listed_pull_request_facts, valid_episode,
};
use dure_backend_client::local_stream::LocalStream;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::BufReader;

use crate::agent_change_feed::{self, AgentChangeTopic};
use crate::agent_conversation_outcome::{
    ConversationAttention, ConversationOutcome, OUTCOME_TAIL_ROWS, completed_turn_behind,
    latest_turn_completed, read_tail,
};
use crate::agent_final_response::{AnswerSource, chat_answer, cut, terminal_source};
use crate::agent_recovery::{self, passing_fault};
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_from};
use crate::hmux_session_inspection::{
    AgentRuntimeAttention, AgentRuntimeLifecycle, AgentRuntimeState, HmuxSessionInspection,
};
use crate::host_pass::HostReading;
use crate::limit_stop::limit_stop;
use crate::{BackendDispatchError, BackendRequest, ServiceState, now_ms};

pub(crate) const LIST_OPERATION: &str = "agent_unfinished.list";
pub(crate) const DISMISS_OPERATION: &str = "agent_unfinished.dismiss";
pub const SUBSCRIBE_OPERATION: &str = "agent_unfinished.changes.subscribe";
pub(crate) const MAX_AGENTS: usize = 128;
pub(crate) const REST_AFTER_MS: i64 = 60 * 60 * 1_000;

/// Live terminal observations (from the shared Host pass) and change
/// announcements for unfinished Agents.
pub(crate) struct AgentUnfinished {
    changes: AgentChangeTopic,
    terminals: Mutex<BTreeMap<AgentIdV1, ObservedTerminal>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TerminalKey {
    terminal_epoch: String,
    lifecycle: AgentRuntimeLifecycle,
    attention: AgentRuntimeAttention,
    attention_id: Option<String>,
    turn_completed_count: u64,
    at_rest: bool,
}

impl TerminalKey {
    fn from_runtime(terminal_epoch: &str, runtime: &AgentRuntimeState) -> Option<Self> {
        runtime.is_well_formed(terminal_epoch).then(|| Self {
            terminal_epoch: terminal_epoch.to_owned(),
            lifecycle: runtime.lifecycle,
            attention: runtime.attention,
            attention_id: runtime.attention_id().map(str::to_owned),
            turn_completed_count: runtime.turn_completed_count(),
            at_rest: runtime.may_be_at_rest(terminal_epoch) && !runtime.has_background_work(),
        })
    }
}

#[derive(Clone, Debug)]
struct ObservedTerminal {
    key: TerminalKey,
    since_ms: i64,
    announced: bool,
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
        })
    }

    pub(crate) fn runtime_changed(&self, agent_id: &AgentIdV1) {
        self.changes.announce(agent_id);
    }

    /// Records a healthy Host pass reading and announces once on exit, settled
    /// error, crossing `REST_AFTER_MS`, or resuming activity after announcing.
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

    pub(crate) fn record_terminal_state(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
        runtime: &AgentRuntimeState,
        now: i64,
    ) {
        let Some(key) = TerminalKey::from_runtime(terminal_epoch, runtime) else {
            return;
        };
        let mut terminals = self.terminals.lock().unwrap_or_else(PoisonError::into_inner);
        let announce = match terminals.get_mut(agent_id) {
            Some(existing) if existing.key == key => {
                let threshold = if key.at_rest && key.attention == AgentRuntimeAttention::None {
                    Some(REST_AFTER_MS)
                } else if key.attention == AgentRuntimeAttention::Error {
                    Some(PASSING_FAULT_DECIDED_WITHIN_MS)
                } else {
                    None
                };
                if !existing.announced
                    && threshold.is_some_and(|wait| now.saturating_sub(existing.since_ms) >= wait)
                {
                    existing.announced = true;
                    true
                } else {
                    false
                }
            }
            existing => {
                let was_announced = existing.as_ref().is_some_and(|obs| obs.announced);
                let announced = key.lifecycle == AgentRuntimeLifecycle::Exited;
                let since_ms = error_since_ms(&key, runtime, now);
                terminals.insert(
                    agent_id.clone(),
                    ObservedTerminal {
                        key,
                        since_ms,
                        announced,
                    },
                );
                was_announced || announced
            }
        };
        drop(terminals);
        if announce {
            self.changes.announce(agent_id);
        }
    }

    fn terminal_snapshot(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
    ) -> Option<ObservedTerminal> {
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(agent_id)
            .filter(|obs| obs.key.terminal_epoch == terminal_epoch)
            .cloned()
    }

    #[cfg(test)]
    pub(crate) fn feed(&self) -> agent_change_feed::AgentChangeFeed {
        self.changes.feed_with_coalesce(std::time::Duration::ZERO)
    }
}

fn error_since_ms(key: &TerminalKey, runtime: &AgentRuntimeState, now: i64) -> i64 {
    if key.attention == AgentRuntimeAttention::Error {
        runtime
            .attention_since_unix_ms()
            .and_then(|ts| i64::try_from(ts).ok())
            .map_or(now, |ts| ts.min(now))
    } else {
        now
    }
}

pub(super) async fn handle_subscription(
    state: Arc<ServiceState>,
    reader: BufReader<LocalStream>,
    request: BackendRequest,
) -> io::Result<()> {
    agent_change_feed::handle_subscription(state, reader, request, |state| {
        &state.agent_unfinished.changes
    })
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
    let agent_ids: BTreeSet<_> = body.agent_ids.into_iter().collect();
    if body.schema_version != AGENT_UNFINISHED_SCHEMA_VERSION_V1
        || agent_ids.is_empty()
        || agent_ids.len() > MAX_AGENTS
    {
        return Err(request_invalid());
    }
    let agent_ids: Vec<_> = agent_ids.into_iter().collect();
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
        let dismissed = dismissals.get(agent_id).map(String::as_str);
        if let Some(entry) =
            evaluate_with(state, agent_id, &scheduled, dismissed, None, now).await?
        {
            unfinished.push(entry);
        }
    }
    Ok(json!({ "schemaVersion": 1, "unfinished": unfinished }))
}

pub(crate) async fn dismiss(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let body: DismissBodyV1 = serde_json::from_value(body.clone()).map_err(|_| request_invalid())?;
    if body.schema_version != AGENT_UNFINISHED_SCHEMA_VERSION_V1 || !valid_episode(&body.episode) {
        return Err(request_invalid());
    }
    let dismissal = AgentUnfinishedDismissalV1 {
        agent_id: body.agent_id,
        episode: body.episode,
        dismissed_at_ms: now_ms().map_err(|_| unavailable())?,
    };
    let store = Arc::clone(&state.store);
    let unfinished = Arc::clone(&state.agent_unfinished);
    let write = dismissal.clone();
    // Run to completion even if the caller disconnects so other clients hear.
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
    host_override: Option<&HmuxSessionInspection>,
    now: i64,
) -> Result<Option<AgentUnfinishedV1>, BackendDispatchError> {
    let scheduled = state
        .store
        .scheduled_agents()
        .await
        .map_err(|_| unavailable())?;
    let dismissal = state
        .store
        .agent_unfinished_dismissal(agent_id)
        .await
        .map_err(|_| unavailable())?;
    evaluate_with(
        state,
        agent_id,
        &scheduled,
        dismissal.as_ref().map(|row| row.episode.as_str()),
        host_override,
        now,
    )
    .await
}

/// Uncommitted or unpushed work left in `agent_id`'s dedicated worktree, if
/// the spawn succeeded and its PR is not merged. Enriches existing
/// `child_result_delivery` notices in place without a second message.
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

struct Candidate {
    episode: String,
    trigger: AgentUnfinishedTriggerV1,
    cause: Option<AgentUnfinishedCauseV1>,
    observed_at_ms: i64,
    chat_text: Option<String>,
    selection: AgentRuntimeSelectionV1,
    authority: AgentRuntimeBindingAuthorityV1,
}

async fn evaluate_with(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    scheduled: &BTreeSet<AgentIdV1>,
    dismissed_episode: Option<&str>,
    host_override: Option<&HmuxSessionInspection>,
    now: i64,
) -> Result<Option<AgentUnfinishedV1>, BackendDispatchError> {
    if scheduled.contains(agent_id) {
        return Ok(None);
    }
    let observed = read_from(&state.store, agent_id)
        .await
        .map_err(|_| unavailable())?;
    if matches!(observed, AgentRuntimeObservedV1::Unmanaged) || observed.is_removed() {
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
    let Some(candidate) =
        classify_runtime(state, agent_id, observed, receipt.as_ref(), host_override, now).await?
    else {
        return Ok(None);
    };
    if dismissed_episode == Some(candidate.episode.as_str()) || has_merged_pr(state, agent_id).await? {
        return Ok(None);
    }
    let worktree = match receipt.as_ref() {
        Some(receipt) => inspect_dedicated_worktree(state, receipt).await,
        None => None,
    };
    let qualifies = match candidate.trigger {
        AgentUnfinishedTriggerV1::Stopped => worktree.is_some(),
        AgentUnfinishedTriggerV1::Ended | AgentUnfinishedTriggerV1::Rested => {
            candidate.cause.is_some() || worktree.is_some()
        }
    };
    if !qualifies {
        return Ok(None);
    }
    let last_sentence = read_last_sentence(
        state,
        &candidate.selection,
        &candidate.authority,
        candidate.chat_text,
        host_override,
    )
    .await;
    Ok(Some(AgentUnfinishedV1 {
        agent_id: agent_id.clone(),
        episode: candidate.episode,
        trigger: candidate.trigger,
        cause: candidate.cause,
        worktree,
        last_sentence,
        observed_at_ms: candidate.observed_at_ms,
    }))
}

async fn classify_runtime(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    observed: AgentRuntimeObservedV1,
    receipt: Option<&AgentSpawnJournalReceiptV1>,
    host_override: Option<&HmuxSessionInspection>,
    now: i64,
) -> Result<Option<Candidate>, BackendDispatchError> {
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
            Ok(Some(Candidate {
                episode: format!("stopped:{}", close.intent.operation_id.as_str()),
                trigger: AgentUnfinishedTriggerV1::Stopped,
                cause: None,
                observed_at_ms: close.updated_at_ms,
                chat_text: None,
                selection: close.intent.source,
                authority: close.intent.source_authority,
            }))
        }
        AgentRuntimeObservedV1::Transitioning {
            transition,
            source_close,
        } => {
            let op = transition.intent.operation_id.as_str();
            let rev = transition.journal_revision;
            if transition.state == AgentRuntimeTransitionStateV1::RepairRequired {
                return Ok(Some(Candidate {
                    episode: format!("repair:{op}:{rev}"),
                    trigger: AgentUnfinishedTriggerV1::Ended,
                    cause: Some(AgentUnfinishedCauseV1::CutOff),
                    observed_at_ms: transition.updated_at_ms,
                    chat_text: None,
                    selection: transition.intent.source,
                    authority: transition.intent.source_authority,
                }));
            }
            if source_close.is_some()
                || !transition.is_resting()
                || now.saturating_sub(transition.updated_at_ms) < REST_AFTER_MS
            {
                return Ok(None);
            }
            let mut chat_text = None;
            let cause = if transition.resting_failure().is_some() {
                if agent_recovery::holds_turn(state, agent_id)
                    .await
                    .unwrap_or(true)
                {
                    return Ok(None);
                }
                Some(AgentUnfinishedCauseV1::Error)
            } else if let Some(binding) = transition.dormant_conversation() {
                if let Some(page) = read_tail(&state.store, binding, OUTCOME_TAIL_ROWS)
                    .await
                    .map_err(|_| unavailable())?
                {
                    chat_text = chat_tail_text(&page);
                    chat_quiet_cause(state, &page).await?
                } else {
                    None
                }
            } else {
                None
            };
            Ok(Some(Candidate {
                episode: format!("rest:{op}:{rev}"),
                trigger: AgentUnfinishedTriggerV1::Rested,
                cause,
                observed_at_ms: transition.updated_at_ms,
                chat_text,
                selection: transition.intent.source,
                authority: transition.intent.source_authority,
            }))
        }
        AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => match *authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                classify_chat(state, agent_id, *selection, binding, now).await
            }
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                classify_terminal(state, agent_id, *selection, authority, host_override, now).await
            }
        },
    }
}

async fn classify_chat(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: AgentRuntimeSelectionV1,
    binding: AgentInteractionBindingV1,
    now: i64,
) -> Result<Option<Candidate>, BackendDispatchError> {
    let Some(page) = read_tail(&state.store, &binding, OUTCOME_TAIL_ROWS)
        .await
        .map_err(|_| unavailable())?
    else {
        return Ok(None);
    };
    let repairing = page
        .latest_failure
        .as_ref()
        .and_then(|f| f.held_until_ms)
        .is_some_and(|until| now < until);
    if !page.pending_requests.is_empty() || repairing {
        return Ok(None);
    }
    let outcome = ConversationOutcome::read(&page, &state.agent_conversation_runtimes);
    if outcome.activity.person_wait.is_some() {
        return Ok(None);
    }
    let chat_text = chat_answer(&outcome)
        .and_then(|src| match src {
            AnswerSource::Timeline(text) => Some(text),
            AnswerSource::Native { .. } => None,
        })
        .or_else(|| chat_tail_text(&page));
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
            if error_settling(state, agent_id, None, outcome.activity.last_activity_ms, now).await {
                return Ok(None);
            }
            Some(AgentUnfinishedCauseV1::Error)
        } else if page.active_turn.is_some() {
            Some(AgentUnfinishedCauseV1::CutOff)
        } else {
            chat_quiet_cause(state, &page).await?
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
        if error_settling(state, agent_id, None, fail_at, now).await {
            return Ok(None);
        }
        let fail_id = outcome.latest_failure.as_ref().map_or("err", |id| id.as_str());
        (
            format!("chat-fail:{sid}:{fail_id}"),
            AgentUnfinishedTriggerV1::Ended,
            Some(AgentUnfinishedCauseV1::Error),
            fail_at,
        )
    } else {
        if now.saturating_sub(outcome.activity.last_activity_ms) < REST_AFTER_MS {
            return Ok(None);
        }
        let latest = latest_turn_completed(&state.store, &page.binding)
            .await
            .map_err(|_| unavailable())?;
        let cause = if last_turn_canceled(&page) {
            Some(AgentUnfinishedCauseV1::CutOff)
        } else if latest.is_none() {
            Some(AgentUnfinishedCauseV1::NoCompletedTurn)
        } else {
            None
        };
        (
            format!(
                "chat-rest:{sid}:{}:{}",
                latest.unwrap_or(0),
                outcome.activity.last_activity_ms
            ),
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
        chat_text,
        selection,
        authority: AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding },
    }))
}

async fn chat_quiet_cause(
    state: &ServiceState,
    page: &AgentTimelinePageV1,
) -> Result<Option<AgentUnfinishedCauseV1>, BackendDispatchError> {
    if last_turn_canceled(page) {
        return Ok(Some(AgentUnfinishedCauseV1::CutOff));
    }
    let latest = latest_turn_completed(&state.store, &page.binding)
        .await
        .map_err(|_| unavailable())?;
    Ok(latest.is_none().then_some(AgentUnfinishedCauseV1::NoCompletedTurn))
}

async fn error_settling(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    host: Option<&HmuxSessionInspection>,
    since_ms: i64,
    now: i64,
) -> bool {
    if agent_recovery::holds_turn(state, agent_id)
        .await
        .unwrap_or(true)
    {
        return true;
    }
    if let Some(host) = host
        && passing_fault::is_repaired(state, agent_id, host, since_ms, now)
            .await
            .unwrap_or(true)
    {
        return true;
    }
    match limit_stop(state, agent_id, host, now).await {
        Ok(Some(stop)) => stop.is_settling(since_ms, now),
        Ok(None) => false,
        Err(_) => true,
    }
}

async fn classify_terminal(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: AgentRuntimeSelectionV1,
    authority: dure_app::AgentCheckpointBindingAuthorityV1,
    host_override: Option<&HmuxSessionInspection>,
    now: i64,
) -> Result<Option<Candidate>, BackendDispatchError> {
    let epoch = authority.terminal_epoch.clone();
    if state.host_absences.archives(&authority) {
        return Ok(Some(Candidate {
            episode: format!("term-gone:{epoch}"),
            trigger: AgentUnfinishedTriggerV1::Ended,
            cause: None,
            observed_at_ms: selection.updated_at_ms,
            chat_text: None,
            selection,
            authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
        }));
    }
    let cached = state.agent_unfinished.terminal_snapshot(agent_id, &epoch);
    let host = host_override.filter(|host| host.terminal_epoch == epoch);
    let Some(obs) = host
        .and_then(|host| terminal_from_inspection(host, cached.as_ref(), now))
        .or(cached)
    else {
        return Ok(None);
    };
    let key = &obs.key;
    let (episode, trigger, cause) = if key.lifecycle == AgentRuntimeLifecycle::Exited {
        let cause = if key.attention == AgentRuntimeAttention::Error {
            Some(AgentUnfinishedCauseV1::Error)
        } else if key.turn_completed_count == 0 {
            Some(AgentUnfinishedCauseV1::NoCompletedTurn)
        } else {
            None
        };
        (format!("term-exit:{epoch}"), AgentUnfinishedTriggerV1::Ended, cause)
    } else if key.attention == AgentRuntimeAttention::Error {
        if now.saturating_sub(obs.since_ms) < PASSING_FAULT_DECIDED_WITHIN_MS
            || error_settling(state, agent_id, host, obs.since_ms, now).await
        {
            return Ok(None);
        }
        let att = key.attention_id.as_deref().unwrap_or("err");
        (
            format!("term-err:{epoch}:{}:{att}", key.turn_completed_count),
            AgentUnfinishedTriggerV1::Ended,
            Some(AgentUnfinishedCauseV1::Error),
        )
    } else if key.at_rest && key.attention == AgentRuntimeAttention::None {
        if now.saturating_sub(obs.since_ms) < REST_AFTER_MS {
            return Ok(None);
        }
        let cause = (key.turn_completed_count == 0).then_some(AgentUnfinishedCauseV1::NoCompletedTurn);
        (
            format!("term-rest:{epoch}:{}", key.turn_completed_count),
            AgentUnfinishedTriggerV1::Rested,
            cause,
        )
    } else {
        return Ok(None);
    };
    Ok(Some(Candidate {
        episode,
        trigger,
        cause,
        observed_at_ms: obs.since_ms,
        chat_text: None,
        selection,
        authority: AgentRuntimeBindingAuthorityV1::NativeCli { authority },
    }))
}

fn terminal_from_inspection(
    host: &HmuxSessionInspection,
    cached: Option<&ObservedTerminal>,
    now: i64,
) -> Option<ObservedTerminal> {
    if crate::run_links::terminal_exited(host) {
        return Some(ObservedTerminal {
            key: TerminalKey {
                terminal_epoch: host.terminal_epoch.clone(),
                lifecycle: AgentRuntimeLifecycle::Exited,
                attention: host
                    .agent_runtime_state
                    .as_ref()
                    .map_or(AgentRuntimeAttention::None, |s| s.attention),
                attention_id: host.attention_id().map(str::to_owned),
                turn_completed_count: host.turn_completed_count().unwrap_or(0),
                at_rest: false,
            },
            since_ms: cached.map_or(now, |c| c.since_ms),
            announced: true,
        });
    }
    let runtime = host.agent_runtime_state.as_ref()?;
    let key = TerminalKey::from_runtime(&host.terminal_epoch, runtime)?;
    let same_cached = cached.filter(|c| c.key == key).map(|c| c.since_ms);
    let since_ms = if key.attention == AgentRuntimeAttention::Error {
        runtime
            .attention_since_unix_ms()
            .and_then(|ts| i64::try_from(ts).ok())
            .map(|ts| ts.min(now))
            .or(same_cached)
            .unwrap_or(now)
    } else if key.at_rest && key.attention == AgentRuntimeAttention::None {
        host.semantic_idle_age()
            .ok()
            .and_then(|age| i64::try_from(age.as_millis()).ok())
            .map(|age_ms| now.saturating_sub(age_ms))
            .or(same_cached)
            .unwrap_or(now)
    } else {
        now
    };
    Some(ObservedTerminal {
        key,
        since_ms,
        announced: cached.is_some_and(|c| c.announced),
    })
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
    let facts = listed_pull_request_facts(&events, |subject| &subject.agent_id == agent_id);
    Ok(facts.iter().any(|f| f.state == PullRequestStateV1::Merged)
        && !facts
            .iter()
            .any(|f| matches!(f.state, PullRequestStateV1::Opened | PullRequestStateV1::Reopened)))
}

fn last_turn_canceled(page: &AgentTimelinePageV1) -> bool {
    page.rows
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
        .unwrap_or(false)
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

async fn read_last_sentence(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentRuntimeBindingAuthorityV1,
    chat_text: Option<String>,
    host_override: Option<&HmuxSessionInspection>,
) -> Option<String> {
    let raw = match chat_text {
        Some(text) => Some(text),
        None => match authority {
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
                match read_tail(&state.store, binding, OUTCOME_TAIL_ROWS).await {
                    Ok(Some(page)) => match chat_tail_text(&page) {
                        Some(text) => Some(text),
                        None => completed_turn_behind(&state.store, &page.binding)
                            .await
                            .ok()
                            .flatten()
                            .and_then(|turn| turn.final_response),
                    },
                    _ => None,
                }
            }
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                match terminal_source(selection, authority, host_override) {
                    Some(source) => source.read(state).await,
                    None => None,
                }
            }
        },
    }?;
    last_sentence(&raw)
}

/// Extracts a bounded, single-line last sentence from an Agent's message.
pub(crate) fn last_sentence(text: &str) -> Option<String> {
    let mut in_fence = false;
    let mut best_prose: Option<&str> = None;
    let mut last_non_empty: Option<&str> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        last_non_empty = Some(trimmed);
        if !in_fence {
            best_prose = Some(trimmed);
        }
    }
    let line = best_prose.or(last_non_empty)?;
    let collapsed = line
        .trim_start_matches(['>', '#', '-', '*', ' '])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let sentence = split_last_sentence(&collapsed);
    let max_with_ellipsis = MAX_UNFINISHED_LAST_SENTENCE_BYTES_V1.saturating_sub('…'.len_utf8());
    let (shown, truncated) = cut(sentence, max_with_ellipsis);
    if truncated {
        Some(format!("{}…", shown.trim_end()))
    } else {
        Some(sentence.to_owned())
    }
}

fn split_last_sentence(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut last_break = None;
    for (idx, ch) in line.char_indices() {
        let next = idx + ch.len_utf8();
        if next >= line.len() {
            break;
        }
        let is_break = match ch {
            '.' | '!' | '?' => bytes.get(next).is_some_and(u8::is_ascii_whitespace),
            '。' | '！' | '？' => true,
            _ => false,
        };
        if is_break {
            let tail = line[next..].trim_start();
            if tail.chars().count() >= 4 {
                last_break = Some(line.len() - tail.len());
            }
        }
    }
    last_break.map_or(line, |offset| &line[offset..])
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
}
