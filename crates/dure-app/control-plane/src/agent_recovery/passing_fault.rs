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
    AgentCheckpointBindingAuthorityV1, AgentIdV1, AgentNativeTurnFailureV1,
    AgentPassingFaultCauseV1, AgentRecoveryAttemptV1, AgentRecoveryStopV1, AgentRecoveryStore as _,
    AgentRuntimeSelectionV1, AgentTurnFailureCauseV1, AgentTurnFailureReasonV1, DomainStoreErrorV1,
};
use dure_provider_profile::transcript::{ApiError, writes_api_errors};

use super::{LimitDecisionV1, NativeObservationV1, unread};
use crate::ServiceState;
use crate::account_usage::BackendHttp;
use crate::agent_runtime_transition_apply::source_background_work::last_turn_finished_at;
use crate::agent_runtime_transition_apply::{self, native_source_conversation};
use crate::hmux_session_inspection::HmuxSessionInspection;

/// What the agent is told as it goes on.
pub(super) const CONTINUATION: &str = "Your last answer was cut off by a lost connection or a \
    fault at the provider. Continue where you left off; before you run a command again that you \
    had started, check what it has done.";
/// How long after it a fault is still taken up. The work has moved on from an
/// older one, such as one from before Dure went on by itself.
const TAKEN_WITHIN_MS: i64 = 60 * 60 * 1_000;
/// How soon a provider that did not answer is asked again.
pub(super) const UNREACHED_RECHECK_MS: i64 = 15_000;
const REACH_TIMEOUT: Duration = Duration::from_secs(5);
/// How long recovery gets to take up a new fault: a Host pass, and the time
/// Claude gets to write its record.
const DECIDES_WITHIN_MS: i64 = 45_000;
/// How long after a try was due its error stays no news, by the time this
/// backend ran. One that still waits for the provider then goes on waiting,
/// but whoever started the agent may have a way to go on without it.
const REPAIRS_WITHIN_MS: i64 = 60 * 60 * 1_000;

/// The provider error `attention_id` the Host shows, when Claude's records
/// say that it passes.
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
    let recorded = match &conversation {
        Some(conversation) => {
            agent_runtime_transition_apply::api_error(state, source, conversation).await
        }
        None => None,
    };
    let decision = match recorded {
        Some(error) if let Some(cause) = passing(&error, observed_at_ms) => {
            // The attempt owns the episode now.
            state.native_limits.forget(agent_id);
            state.native_limits.saw_fault(agent_id, cause);
            let last_turn_finished_at_ms = match &conversation {
                Some(conversation) => last_turn_finished_at(state, source, conversation).await,
                None => None,
            };
            return NativeObservationV1::Failure {
                failure: AgentNativeTurnFailureV1 {
                    terminal_epoch: epoch.clone(),
                    attention_id: attention_id.to_owned(),
                    reason: AgentTurnFailureReasonV1::ProviderError,
                    observed_at_ms,
                    turn_completed_count: inspection.turn_completed_count(),
                    limit_resets_at_ms: None,
                    source_credential_generation: None,
                },
                last_turn_finished_at_ms,
                passes: true,
                group: None,
            };
        }
        Some(_) => LimitDecisionV1::NeverALimit,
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

fn passing(error: &ApiError, observed_at_ms: i64) -> Option<AgentPassingFaultCauseV1> {
    let written_at_ms = i64::try_from(error.written_at_ms?).ok()?;
    if observed_at_ms.saturating_sub(written_at_ms) > TAKEN_WITHIN_MS {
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
        || !writes_api_errors(&host.provider_id)
    {
        return Ok(false);
    }
    let attempts = state.store.agent_recovery_attempts(agent_id).await?;
    let attempt = attempts.iter().rev().find(|attempt| {
        matches!(attempt, AgentRecoveryAttemptV1::Native(record)
            if record.native_failure.terminal_epoch == host.terminal_epoch
                && Some(record.native_failure.attention_id.as_str()) == host.attention_id())
    });
    Ok(match attempt {
        Some(attempt) => {
            attempt.stopped().is_none()
                && attempt
                    .resume_at_ms()
                    .is_some_and(|at| now_ms.saturating_sub(at.max(since_ms)) < REPAIRS_WITHIN_MS)
        }
        None => now_ms.saturating_sub(since_ms) < DECIDES_WITHIN_MS,
    })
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
    let waits = state.store.agent_recovery_waits().await?;
    if !waits.iter().any(|wait| {
        wait.repairs_passing_fault && wait.agent_id == *agent_id && wait.attempt_id == attempt_id
    }) {
        return Ok(false);
    }
    if !go_on {
        let left = state
            .store
            .stop_agent_recovery(attempt_id, &AgentRecoveryStopV1::Superseded)
            .await?;
        return Ok(left.stopped().is_some());
    }
    let waited = state
        .store
        .end_passing_fault_wait(attempt_id, now_ms)
        .await?;
    if waited {
        state.goal_wakeup.notify_one();
    }
    Ok(waited)
}

/// Whether the provider answers over the network this computer is on now. A
/// computer that moved to another network is never offline for long, but its
/// first requests there often fail as the one before did. Any HTTP answer
/// will do: nothing is asked, and no login is sent. Each look connects anew,
/// since a connection kept open may belong to the network it left.
pub(super) async fn reaches_provider() -> bool {
    BackendHttp::with_timeout(REACH_TIMEOUT)
        .answers(&provider_url())
        .await
}

/// Where the Claude Code this backend starts sends its requests.
fn provider_url() -> String {
    #[cfg(test)]
    if let Some(url) = PROVIDER.with_borrow(Clone::clone) {
        return url;
    }
    std::env::var("ANTHROPIC_BASE_URL")
        .ok()
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| "https://api.anthropic.com".to_owned())
}

#[cfg(test)]
thread_local! {
    /// Where a test's provider answers.
    pub(crate) static PROVIDER: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}
