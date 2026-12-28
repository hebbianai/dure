//! An Agent whose turn a passing fault cut off goes on by itself (#4529).
//!
//! A lost connection, an overloaded provider or a server error ends a Claude
//! Code turn, and Claude waits for input that nobody sends. The Host calls
//! every such end a provider error, as it does a refused request; Claude's own
//! record of the error tells them apart. For one that passes, recovery's
//! attempt waits a short while, and until the provider answers this computer,
//! and sends the same terminal one prompt. The store holds the waits and
//! counts the tries.

use std::time::Duration;

use dure_app::{
    AGENT_RECOVERY_LEFT_STOPPED_V1, AgentCheckpointBindingAuthorityV1, AgentIdV1,
    AgentNativeRecoveryContinuationV1, AgentNativeRecoveryRecordV1, AgentNativeTurnFailureV1,
    AgentPassingFaultCauseV1, AgentRecoveryAttemptV1, AgentRecoveryStopV1, AgentRecoveryStore as _,
    AgentRecoveryWaitV1, AgentRuntimeSelectionV1, AgentTurnFailureCauseV1,
    AgentTurnFailureReasonV1, DomainStore, DomainStoreErrorV1, PASSING_FAULT_DECIDED_WITHIN_MS,
    PASSING_FAULT_REPAIRED_WITHIN_MS, PASSING_FAULT_TAKEN_WITHIN_MS, repairs_terminal_faults,
};
use dure_provider_profile::codex_base_url;
use dure_provider_profile::transcript::{ApiError, writes_api_errors};

use super::limit_episodes::{AgentFaultOutcomeV1, AgentFaultOverV1, DialogDecisionV1};
use super::{LimitDecisionV1, NativeObservationV1, unread};
use crate::ServiceState;
use crate::account_usage::BackendHttp;
use crate::agent_runtime_transition_apply::source_background_work::last_turn_finished_at;
use crate::agent_runtime_transition_apply::{self, native_source_conversation};
use crate::hmux_session_inspection::HmuxSessionInspection;

/// How soon a provider that did not answer is asked again.
pub(super) const UNREACHED_RECHECK_MS: i64 = 15_000;
const REACH_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the turn of an agent told to go on gets to start.
const STARTS_WITHIN_MS: i64 = 60_000;

/// The provider error `attention_id` the Host shows, when it passes: as
/// Claude's records say, or as Codex's driver only reports one that does.
pub(super) async fn observe(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    inspection: &HmuxSessionInspection,
    attention_id: &str,
    observed_at_ms: i64,
) -> NativeObservationV1 {
    let (agent_id, epoch) = (&source.agent_id, &inspection.terminal_epoch);
    let conversation = native_source_conversation(authority, inspection);
    // The cause where it is known, once the fault was found to pass.
    let found = if !writes_api_errors(source.provider_id.as_str()) {
        let since_ms = inspection
            .attention_since_unix_ms()
            .and_then(|at| i64::try_from(at).ok());
        Some(
            since_ms
                .is_none_or(|at| is_recent(at, observed_at_ms))
                .then_some(None),
        )
    } else if let Some(conversation) = &conversation {
        agent_runtime_transition_apply::api_error(state, source, conversation)
            .await
            .map(|error| passing(&error, observed_at_ms).map(Some))
    } else {
        None
    };
    let decision = match found {
        Some(Some(cause)) => {
            // The attempt owns the episode now.
            state.native_limits.forget(agent_id);
            state
                .native_limits
                .note_fault(agent_id, epoch, attention_id, |fault| {
                    fault.cause = cause;
                });
            let last_turn_finished_at_ms = match &conversation {
                Some(conversation) => last_turn_finished_at(state, source, conversation).await,
                None => None,
            };
            return NativeObservationV1::Failure {
                failure: Box::new(AgentNativeTurnFailureV1 {
                    terminal_epoch: epoch.clone(),
                    attention_id: attention_id.to_owned(),
                    reason: AgentTurnFailureReasonV1::ProviderError,
                    observed_at_ms,
                    turn_completed_count: inspection.turn_completed_count(),
                    limit_resets_at_ms: None,
                    source_credential_generation: None,
                }),
                last_turn_finished_at_ms,
                passes: true,
                reached: None,
                policy_revision: None,
            };
        }
        Some(None) => LimitDecisionV1::NeverALimit,
        None => unread(
            state
                .native_limits
                .unread_since(agent_id, epoch, attention_id),
            observed_at_ms,
        ),
    };
    state
        .native_limits
        .decide(agent_id, epoch, attention_id, decision, None);
    NativeObservationV1::Nothing
}

fn is_recent(cut_at_ms: i64, observed_at_ms: i64) -> bool {
    observed_at_ms.saturating_sub(cut_at_ms) <= PASSING_FAULT_TAKEN_WITHIN_MS
}

fn passing(error: &ApiError, observed_at_ms: i64) -> Option<AgentPassingFaultCauseV1> {
    let written_at_ms = i64::try_from(error.written_at_ms?).ok()?;
    if !is_recent(written_at_ms, observed_at_ms) {
        return None;
    }
    AgentTurnFailureCauseV1 {
        error: error.error.clone(),
        status: error.status,
        required_runtime_version: None,
    }
    .passing()
}

/// Whether the error a child's terminal shows, held back since `since_ms`, is
/// no news yet for whoever started the child: recovery goes on after it, or
/// has not said yet whether it does.
pub(crate) async fn is_repaired(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    host: &HmuxSessionInspection,
    since_ms: i64,
    now_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    if host.settled_turn_failure() != Some(AgentTurnFailureReasonV1::ProviderError)
        || !repairs_terminal_faults(&host.provider_id)
    {
        return Ok(false);
    }
    let Some(attention_id) = host.attention_id() else {
        return Ok(false);
    };
    let attempt = attempt_after(state, agent_id, &host.terminal_epoch, attention_id).await?;
    Ok(match attempt {
        Some(attempt) => {
            attempt.stopped.is_none()
                && attempt.resume_at_ms.is_some_and(|at| {
                    now_ms.saturating_sub(at.max(since_ms)) < PASSING_FAULT_REPAIRED_WITHIN_MS
                })
        }
        None => now_ms.saturating_sub(since_ms) < PASSING_FAULT_DECIDED_WITHIN_MS,
    })
}

async fn attempt_after(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    terminal_epoch: &str,
    attention_id: &str,
) -> Result<Option<AgentNativeRecoveryRecordV1>, DomainStoreErrorV1> {
    let attempts = state.store.agent_recovery_attempts(agent_id).await?;
    Ok(attempts
        .into_iter()
        .rev()
        .find_map(|attempt| match attempt {
            AgentRecoveryAttemptV1::Native(record)
                if record.native_failure.terminal_epoch == terminal_epoch
                    && record.native_failure.attention_id == attention_id =>
            {
                Some(*record)
            }
            _ => None,
        }))
}

/// Whether an error calls the person.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FaultCallV1 {
    Now,
    /// Recovery goes on after it, or has not said yet whether it does.
    NotYet,
    /// The person left the agent stopped there.
    Never,
}

/// What became of the error `record` was made for; none while it waits.
fn outcome(
    state: &ServiceState,
    record: &AgentNativeRecoveryRecordV1,
    now_ms: i64,
) -> Option<AgentFaultOutcomeV1> {
    match (&record.stopped, &record.continuation) {
        (Some(AgentRecoveryStopV1::Failed { code }), _)
            if code == AGENT_RECOVERY_LEFT_STOPPED_V1 =>
        {
            Some(AgentFaultOutcomeV1::Left)
        }
        (Some(_), _) => Some(AgentFaultOutcomeV1::Lasts),
        // The Host shows the error until the turn starts.
        (None, AgentNativeRecoveryContinuationV1::Delivered { .. }) => {
            let failure = &record.native_failure;
            let starts = state
                .native_limits
                .fault(&record.agent_id)
                .filter(|fault| fault.is(&failure.terminal_epoch, &failure.attention_id))
                .and_then(|fault| fault.went_on_at_ms)
                .is_some_and(|at| now_ms.saturating_sub(at) < STARTS_WITHIN_MS);
            Some(if starts {
                AgentFaultOutcomeV1::WentOn
            } else {
                AgentFaultOutcomeV1::Lasts
            })
        }
        (None, _) => None,
    }
}

/// Whether the provider error `attention_id`, seen for `age_ms`, calls the
/// person, by the rule the desktop holds one back by (`faultHeld`).
pub(crate) async fn calls_person(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    terminal_epoch: &str,
    attention_id: &str,
    age_ms: u64,
    now_ms: i64,
) -> Result<FaultCallV1, DomainStoreErrorV1> {
    let agent = state.store.agent(agent_id).await?;
    if !agent.is_some_and(|agent| repairs_terminal_faults(agent.provider_id.as_str())) {
        return Ok(FaultCallV1::Now);
    }
    if let Some(record) = attempt_after(state, agent_id, terminal_epoch, attention_id).await? {
        return Ok(match outcome(state, &record, now_ms) {
            None | Some(AgentFaultOutcomeV1::WentOn) => FaultCallV1::NotYet,
            Some(AgentFaultOutcomeV1::Lasts) => FaultCallV1::Now,
            Some(AgentFaultOutcomeV1::Left) => FaultCallV1::Never,
        });
    }
    let lasts = state.native_limits.over().iter().any(|over| {
        over.agent_id == *agent_id
            && over.terminal_epoch == terminal_epoch
            && over.attention_id == attention_id
    });
    Ok(
        if lasts || age_ms >= PASSING_FAULT_DECIDED_WITHIN_MS.unsigned_abs() {
            FaultCallV1::Now
        } else {
            FaultCallV1::NotYet
        },
    )
}

/// Whether an open `terminal_dialog` (`attention_id`, seen for `age_ms`) calls
/// the person as a question: Claude shows its usage limit as a
/// `terminal_dialog` (#2662, #4724), so while recovery has not yet ruled it
/// out, hold the generic question alert for [`PASSING_FAULT_DECIDED_WITHIN_MS`]
/// (the same grace as `calls_person` and `dialogHeld`). Once confirmed as a
/// limit, return `Never` so the watch marks the dialog heard and a subsequent
/// move commit can never leak it as a question.
pub(crate) async fn dialog_calls_person(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    terminal_epoch: &str,
    attention_id: &str,
    age_ms: u64,
    now_ms: i64,
) -> Result<FaultCallV1, DomainStoreErrorV1> {
    let agent = state.store.agent(agent_id).await?;
    if !agent.is_some_and(|agent| writes_api_errors(agent.provider_id.as_str())) {
        return Ok(FaultCallV1::Now);
    }
    Ok(
        match state
            .native_limits
            .dialog_decision(agent_id, terminal_epoch, attention_id, now_ms)
        {
            DialogDecisionV1::NotALimit => FaultCallV1::Now,
            DialogDecisionV1::Confirmed { .. } => FaultCallV1::Never,
            DialogDecisionV1::Pending => {
                if age_ms >= PASSING_FAULT_DECIDED_WITHIN_MS.unsigned_abs() {
                    FaultCallV1::Now
                } else {
                    FaultCallV1::NotYet
                }
            }
        },
    )
}

/// The latest error of each Agent that recovery is done with, beside the
/// `waits` read before.
pub(crate) async fn over(
    state: &ServiceState,
    waits: &[AgentRecoveryWaitV1],
    now_ms: i64,
) -> Result<Vec<AgentFaultOverV1>, DomainStoreErrorV1> {
    let mut over = state.native_limits.over();
    for attempt in state.store.settled_passing_faults().await? {
        let settled = match attempt {
            AgentRecoveryAttemptV1::Native(record) => {
                let Some(outcome) = outcome(state, &record, now_ms) else {
                    continue;
                };
                AgentFaultOverV1 {
                    agent_id: record.agent_id,
                    terminal_epoch: record.native_failure.terminal_epoch,
                    attention_id: record.native_failure.attention_id,
                    outcome,
                }
            }
            // A Chat's own state says that its fault lasts. Only the person's
            // choice is news.
            AgentRecoveryAttemptV1::Conversation(record) => AgentFaultOverV1 {
                terminal_epoch: format!(
                    "{}:{}",
                    record.source.interaction_session_id, record.source.timeline_epoch
                ),
                attention_id: record.failure.item_id.as_str().to_owned(),
                agent_id: record.source.agent_id,
                outcome: AgentFaultOutcomeV1::Left,
            },
        };
        match over
            .iter_mut()
            .find(|over| over.agent_id == settled.agent_id)
        {
            // A later error of the same Agent.
            Some(open)
                if (&open.terminal_epoch, &open.attention_id)
                    != (&settled.terminal_epoch, &settled.attention_id) => {}
            Some(open) => *open = settled,
            None => over.push(settled),
        }
    }
    over.retain(|over| {
        !waits
            .iter()
            .any(|wait| wait.repairs_passing_fault && wait.agent_id == over.agent_id)
    });
    Ok(over)
}

/// A person chose for the Agent that waits in `attempt_id`: it goes on as
/// soon as the provider answers, or stays stopped. False when that attempt no
/// longer waits, such as one that went on meanwhile.
pub(crate) async fn settle(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    attempt_id: &str,
    go_on: bool,
    now_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let settled = state
        .store
        .settle_passing_fault(agent_id, attempt_id, go_on, now_ms)
        .await?;
    if settled {
        if go_on {
            state.goal_wakeup.notify_one();
        }
        // A Chat shows its attempt; a reader that misses this reads it later.
        let _ = state
            .agent_conversations
            .publish_recovery_change(agent_id)
            .await;
    }
    Ok(settled)
}

/// Whether the provider answers over the network this computer is on now. A
/// computer that moved to another network is never offline for long, but its
/// first requests there often fail as the one before did. Any HTTP answer
/// will do: nothing is asked, and no login is sent. Each look connects anew,
/// since a connection kept open may belong to the network it left.
pub(super) async fn reaches_provider(
    state: &ServiceState,
    attempt: &AgentRecoveryAttemptV1,
) -> bool {
    BackendHttp::with_timeout(REACH_TIMEOUT)
        .answers(&provider_url(state, attempt).await)
        .await
}

/// Where the CLI this backend starts for the attempt's agent sends its
/// requests: Codex's settings can name another address.
async fn provider_url(state: &ServiceState, attempt: &AgentRecoveryAttemptV1) -> String {
    #[cfg(test)]
    if let Some(url) = PROVIDER.with_borrow(Clone::clone) {
        return url;
    }
    let variable = |name: &str| std::env::var(name).ok().filter(|url| !url.is_empty());
    if attempt.provider_id().as_str() != "codex" {
        return variable("ANTHROPIC_BASE_URL")
            .unwrap_or_else(|| "https://api.anthropic.com".to_owned());
    }
    let login = attempt.source_login();
    agent_runtime_transition_apply::provider_home(state, attempt.provider_id(), &login)
        .await
        .and_then(|home| codex_base_url(&home))
        .or_else(|| variable("OPENAI_BASE_URL"))
        .unwrap_or_else(|| "https://chatgpt.com".to_owned())
}

#[cfg(test)]
thread_local! {
    /// Where a test's provider answers.
    pub(crate) static PROVIDER: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}
