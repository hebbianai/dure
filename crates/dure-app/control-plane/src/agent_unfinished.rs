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
    ConversationAttention, ConversationOutcome, OUTCOME_TAIL_ROWS, latest_turn_completed, read_tail,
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

/// Live terminal observations (from the shared Host pass) and change topic.
pub(crate) struct AgentUnfinished {
    changes: AgentChangeTopic,
    terminals: Mutex<BTreeMap<AgentIdV1, ObservedTerminal>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TerminalKey {
    epoch: String,
    lifecycle: AgentRuntimeLifecycle,
    attention: AgentRuntimeAttention,
    attention_id: Option<String>,
    turns: u64,
    at_rest: bool,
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
        if crate::run_links::terminal_exited(host) {
            let key = TerminalKey {
                epoch: host.terminal_epoch.clone(),
                lifecycle: AgentRuntimeLifecycle::Exited,
                attention: host
                    .agent_runtime_state
                    .as_ref()
                    .map_or(AgentRuntimeAttention::None, |s| s.attention),
                attention_id: host.attention_id().map(str::to_owned),
                turns: host.turn_completed_count().unwrap_or(0),
                at_rest: false,
            };
            self.store_terminal(agent_id, key, now, now);
        } else if let Some(runtime) = &host.agent_runtime_state {
            let idle_since = host
                .semantic_idle_age()
                .ok()
                .and_then(|age| i64::try_from(age.as_millis()).ok())
                .map(|age| now.saturating_sub(age));
            self.record_terminal_with_idle(
                agent_id,
                &host.terminal_epoch,
                runtime,
                idle_since,
                now,
            );
        }
    }

    pub(crate) fn record_terminal_state(
        &self,
        agent_id: &AgentIdV1,
        epoch: &str,
        runtime: &AgentRuntimeState,
        now: i64,
    ) {
        self.record_terminal_with_idle(agent_id, epoch, runtime, None, now);
    }

    fn record_terminal_with_idle(
        &self,
        agent_id: &AgentIdV1,
        epoch: &str,
        runtime: &AgentRuntimeState,
        idle_since: Option<i64>,
        now: i64,
    ) {
        if !runtime.is_well_formed(epoch) {
            return;
        }
        let key = TerminalKey {
            epoch: epoch.to_owned(),
            lifecycle: runtime.lifecycle,
            attention: runtime.attention,
            attention_id: runtime.attention_id().map(str::to_owned),
            turns: runtime.turn_completed_count(),
            at_rest: runtime.may_be_at_rest(epoch) && !runtime.has_background_work(),
        };
        let initial_since = if key.attention == AgentRuntimeAttention::Error {
            runtime
                .attention_since_unix_ms()
                .and_then(|ts| i64::try_from(ts).ok())
                .map_or(now, |ts| ts.min(now))
        } else if key.at_rest {
            idle_since.unwrap_or(now)
        } else {
            now
        };
        self.store_terminal(agent_id, key, initial_since, now);
    }

    fn store_terminal(&self, agent_id: &AgentIdV1, key: TerminalKey, initial_since: i64, now: i64) {
        let mut terminals = self
            .terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let announce = match terminals.get_mut(agent_id) {
            Some(cur) if cur.key == key => {
                if initial_since < cur.since_ms {
                    cur.since_ms = initial_since;
                }
                let wait = match (key.at_rest, key.attention) {
                    (true, AgentRuntimeAttention::None) => Some(REST_AFTER_MS),
                    (_, AgentRuntimeAttention::Error) => Some(PASSING_FAULT_DECIDED_WITHIN_MS),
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
                let announced = key.lifecycle == AgentRuntimeLifecycle::Exited;
                terminals.insert(
                    agent_id.clone(),
                    ObservedTerminal {
                        key,
                        since_ms: initial_since,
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

    fn snapshot(&self, agent_id: &AgentIdV1, epoch: &str) -> Option<ObservedTerminal> {
        self.terminals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(agent_id)
            .filter(|obs| obs.key.epoch == epoch)
            .cloned()
    }

    #[cfg(test)]
    pub(crate) fn feed(&self) -> agent_change_feed::AgentChangeFeed {
        self.changes.feed_with_coalesce(std::time::Duration::ZERO)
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

enum AnswerRef {
    Ready(AnswerSource),
    Chat(AgentInteractionBindingV1),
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
    scheduled: &BTreeSet<AgentIdV1>,
    dismissed: Option<&str>,
    host: Option<&HmuxSessionInspection>,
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
    let Some(cand) =
        classify_runtime(state, agent_id, observed, receipt.as_ref(), host, now).await?
    else {
        return Ok(None);
    };
    if dismissed == Some(cand.episode.as_str()) || has_merged_pr(state, agent_id).await? {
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
            if source_close.is_some()
                || !transition.is_resting()
                || now.saturating_sub(transition.updated_at_ms) < REST_AFTER_MS
            {
                return Ok(None);
            }
            let (cause, answer) = if transition.resting_failure().is_some() {
                if agent_recovery::holds_turn(state, agent_id)
                    .await
                    .unwrap_or(true)
                {
                    return Ok(None);
                }
                let answer = answer_ref(
                    &transition.intent.source,
                    &transition.intent.source_authority,
                    None,
                );
                (Some(AgentUnfinishedCauseV1::Error), answer)
            } else if let Some(binding) = transition.dormant_conversation() {
                match read_tail(&state.store, binding, OUTCOME_TAIL_ROWS)
                    .await
                    .map_err(|_| unavailable())?
                {
                    Some(page) => (
                        chat_quiet_cause(state, &page).await?.0,
                        chat_tail_text(&page)
                            .map(AnswerSource::Timeline)
                            .map(AnswerRef::Ready),
                    ),
                    None => (None, None),
                }
            } else {
                let answer = answer_ref(
                    &transition.intent.source,
                    &transition.intent.source_authority,
                    None,
                );
                (None, answer)
            };
            Ok(Some(Candidate {
                episode: format!("rest:{op}:{rev}"),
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
                classify_chat(state, agent_id, binding, now).await
            }
            AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                classify_terminal(state, agent_id, *selection, authority, host, now).await
            }
        },
    }
}

async fn classify_chat(
    state: &ServiceState,
    agent_id: &AgentIdV1,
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
        .is_some_and(|u| now < u);
    if !page.pending_requests.is_empty() || repairing {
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
            if error_settling(
                state,
                agent_id,
                None,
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
            chat_quiet_cause(state, &page).await?.0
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
            return Ok(None);
        }
        let (cause, latest) = chat_quiet_cause(state, &page).await?;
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
        answer,
    }))
}

async fn classify_terminal(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    selection: AgentRuntimeSelectionV1,
    authority: dure_app::AgentCheckpointBindingAuthorityV1,
    host: Option<&HmuxSessionInspection>,
    now: i64,
) -> Result<Option<Candidate>, BackendDispatchError> {
    let epoch = authority.terminal_epoch.as_str();
    let host = host.filter(|h| h.terminal_epoch == epoch);
    if state.host_absences.archives(&authority) {
        return Ok(Some(Candidate {
            episode: format!("term-gone:{epoch}"),
            trigger: AgentUnfinishedTriggerV1::Ended,
            cause: None,
            observed_at_ms: selection.updated_at_ms,
            answer: terminal_source(&selection, &authority, None).map(AnswerRef::Ready),
        }));
    }
    let Some(obs) = state.agent_unfinished.snapshot(agent_id, epoch) else {
        return Ok(None);
    };
    let key = &obs.key;
    let (episode, trigger, cause) = if key.lifecycle == AgentRuntimeLifecycle::Exited {
        let cause = if key.attention == AgentRuntimeAttention::Error {
            Some(AgentUnfinishedCauseV1::Error)
        } else if key.turns == 0 {
            Some(AgentUnfinishedCauseV1::NoCompletedTurn)
        } else {
            None
        };
        (
            format!("term-exit:{epoch}"),
            AgentUnfinishedTriggerV1::Ended,
            cause,
        )
    } else if key.attention == AgentRuntimeAttention::Error {
        if now.saturating_sub(obs.since_ms) < PASSING_FAULT_DECIDED_WITHIN_MS
            || error_settling(state, agent_id, host, obs.since_ms, now).await
        {
            return Ok(None);
        }
        let att = key.attention_id.as_deref().unwrap_or("err");
        (
            format!("term-err:{epoch}:{}:{att}", key.turns),
            AgentUnfinishedTriggerV1::Ended,
            Some(AgentUnfinishedCauseV1::Error),
        )
    } else if key.at_rest && key.attention == AgentRuntimeAttention::None {
        if now.saturating_sub(obs.since_ms) < REST_AFTER_MS {
            return Ok(None);
        }
        let cause = (key.turns == 0).then_some(AgentUnfinishedCauseV1::NoCompletedTurn);
        (
            format!("term-rest:{epoch}:{}", key.turns),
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
        answer: terminal_source(&selection, &authority, host).map(AnswerRef::Ready),
    }))
}

async fn chat_quiet_cause(
    state: &ServiceState,
    page: &AgentTimelinePageV1,
) -> Result<(Option<AgentUnfinishedCauseV1>, Option<i64>), BackendDispatchError> {
    let latest = latest_turn_completed(&state.store, &page.binding)
        .await
        .map_err(|_| unavailable())?;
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
    let cause = if canceled {
        Some(AgentUnfinishedCauseV1::CutOff)
    } else if latest.is_none() {
        Some(AgentUnfinishedCauseV1::NoCompletedTurn)
    } else {
        None
    };
    Ok((cause, latest))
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
            Some(AnswerRef::Chat(binding.clone()))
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
}
