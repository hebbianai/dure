//! An Agent stopped at its provider's usage or rate limit (#2672): when the
//! limit resets, and what account recovery does about the stop.
//!
//! Both are recorded elsewhere: a chat Agent's failed turn and the reset its
//! provider named are in its conversation, a terminal Agent's failure is its
//! Host's, recovery's decision is its attempt, and this host's usage readings
//! say when a used-up window resets. This is the one place that reads them
//! together, for whoever tells a person or an agent about the stop.

use dure_app::{
    AccountRecoveryCauseV1, AgentExecutionProfileV1, AgentIdV1, AgentNativeRecoveryContinuationV1,
    AgentRecoveryAttemptV1, AgentRecoveryStore as _, AgentRuntimeTransitionStore as _,
    AgentTimelinePageV1, AgentTimelineStore as _, AgentTurnEffectStateV1, AgentTurnFailureReasonV1,
    ProviderIdV1, ProviderRecoveryStore as _,
};

use crate::agent_conversation_outcome::read_tail;
use crate::hmux_session_inspection::HmuxSessionInspection;
use crate::{ServiceState, now_ms, utc_minute};

/// How long recovery gets to say what it does with a new stop. It decides
/// as soon as it sees one: a chat's at once, a terminal's within a Host pass.
const DECIDES_WITHIN_MS: i64 = 30 * 1_000;
/// How long a move to another account may take before the stop is news.
const MOVES_WITHIN_MS: i64 = 10 * 60 * 1_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LimitStop {
    /// When the limit resets, as the provider named it for the failed turn,
    /// or this host's usage readings do. `None` when neither says.
    pub(crate) resets_at_ms: Option<i64>,
    pub(crate) recovery: LimitRecovery,
}

/// What account recovery does about the stop.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LimitRecovery {
    /// It has not said yet, or it could not be read.
    Undecided,
    /// It is moving the Agent to another account, or sending its turn again.
    Underway,
    /// It continues the Agent on the same account then.
    ContinuesAt(i64),
    /// It does not continue the Agent.
    LeavesStopped,
}

impl LimitStop {
    /// What the Agent did, after its name.
    pub(crate) const PHRASE: &str = "stopped at its provider's limit";

    /// How long the stop is no news yet: until recovery settles it, the
    /// Agent may go on by itself within moments.
    pub(crate) fn settles_within_ms(&self) -> Option<i64> {
        match self.recovery {
            LimitRecovery::Undecided => Some(DECIDES_WITHIN_MS),
            LimitRecovery::Underway => Some(MOVES_WITHIN_MS),
            LimitRecovery::ContinuesAt(_) | LimitRecovery::LeavesStopped => None,
        }
    }

    /// The stop in sentences that stand alone.
    pub(crate) fn summary(&self) -> String {
        format!("It {}. {}", Self::PHRASE, self.explained())
    }

    /// When the limit resets and what happens then, in sentences.
    pub(crate) fn explained(&self) -> String {
        let reset = match self.resets_at_ms {
            Some(at) => format!("The limit resets at {}.", utc_minute(at)),
            None => "When the limit resets is not known here.".to_owned(),
        };
        match self.recovery {
            LimitRecovery::ContinuesAt(at) => format!(
                "{reset} Account recovery continues it by itself at {}.",
                utc_minute(at)
            ),
            LimitRecovery::LeavesStopped => {
                format!(
                    "{reset} Account recovery does not continue it, and the reset alone does not start it again."
                )
            }
            LimitRecovery::Undecided | LimitRecovery::Underway => reset,
        }
    }
}

/// The limit the Agent is stopped at now, if it is stopped at one. `host` is
/// what the Host of a terminal Agent shows; without it the Agent's chat
/// conversation answers.
pub(crate) async fn limit_stop(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    host: Option<&HmuxSessionInspection>,
) -> Option<LimitStop> {
    if let Some(host) = host {
        return terminal_limit_stop(state, agent_id, host).await;
    }
    let binding = state
        .store
        .agent_interaction_for_agent(agent_id)
        .await
        .ok()??;
    let page = read_tail(&state.store, &binding, 1).await.ok()??;
    chat_limit_stop(state, &page).await
}

/// The limit the last turn of a chat conversation stopped at.
pub(crate) async fn chat_limit_stop(
    state: &ServiceState,
    page: &AgentTimelinePageV1,
) -> Option<LimitStop> {
    let failure = page
        .latest_failure
        .as_ref()
        .filter(|failure| is_limit(failure.reason))?;
    let binding = &page.binding;
    let attempt = page
        .recovery
        .as_ref()
        .filter(|attempt| attempt.failure_item_id == failure.item_id);
    let recovery = match attempt {
        Some(attempt) => {
            // A turn that was not taken is retained for a person.
            let refused = matches!(
                attempt.turn_state,
                Some(AgentTurnEffectStateV1::Failed | AgentTurnEffectStateV1::Uncertain)
            );
            attempted(
                attempt.stopped.is_some() || refused,
                attempt.turn_state.is_some(),
                attempt.resume_at_ms,
            )
        }
        None => unattempted(state, &binding.provider_id, failure.created_at_ms).await,
    };
    let reported = state
        .store
        .reported_limit_reset(binding, failure)
        .await
        .ok()
        .flatten();
    Some(LimitStop {
        resets_at_ms: match reported {
            Some(reported) => Some(reported),
            None => used_up_until(state, &binding.provider_id, &binding.execution_profile).await,
        },
        recovery,
    })
}

/// The limit a terminal Agent's Host shows its last turn stopped at. A Host
/// that names no reason counts when recovery found the limit itself, in the
/// account's usage.
async fn terminal_limit_stop(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    host: &HmuxSessionInspection,
) -> Option<LimitStop> {
    let attention_id = host.attention_id()?;
    let attempt = state
        .store
        .agent_recovery_attempts(agent_id)
        .await
        .unwrap_or_default()
        .into_iter()
        .rev()
        .find_map(|attempt| match attempt {
            AgentRecoveryAttemptV1::Native(record)
                if record.native_failure.terminal_epoch == host.terminal_epoch
                    && record.native_failure.attention_id == attention_id =>
            {
                Some(record)
            }
            _ => None,
        });
    host.settled_turn_failure()
        .or_else(|| Some(attempt.as_ref()?.native_failure.reason))
        .filter(|reason| is_limit(*reason))?;
    let selection = state.store.agent_runtime_selection(agent_id).await.ok()??;
    let recovery = match &attempt {
        Some(attempt) => attempted(
            attempt.stopped.is_some(),
            attempt.continuation != AgentNativeRecoveryContinuationV1::NotStarted,
            attempt.resume_at_ms,
        ),
        None => unattempted(state, &selection.provider_id, now_ms().ok()?).await,
    };
    Some(LimitStop {
        resets_at_ms: match attempt.and_then(|attempt| attempt.native_failure.limit_resets_at_ms) {
            Some(reported) => Some(reported),
            None => {
                used_up_until(state, &selection.provider_id, &selection.execution_profile).await
            }
        },
        recovery,
    })
}

fn is_limit(reason: AgentTurnFailureReasonV1) -> bool {
    reason.account_recovery_cause() == Some(AccountRecoveryCauseV1::Limit)
}

/// What an attempt recovery recorded for the stop does about it. It is over
/// when it stopped; until its continuation has `begun`, one with a resume
/// time waits for it.
fn attempted(stopped: bool, begun: bool, resume_at_ms: Option<i64>) -> LimitRecovery {
    match resume_at_ms {
        _ if stopped => LimitRecovery::LeavesStopped,
        Some(at) if !begun => LimitRecovery::ContinuesAt(at),
        _ => LimitRecovery::Underway,
    }
}

/// What becomes of a stop recovery recorded no attempt for: it may still
/// take up one its provider's policy covered when it happened.
async fn unattempted(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    stopped_at_ms: i64,
) -> LimitRecovery {
    let covered = match state.store.provider_recovery_policy(provider_id).await {
        Ok(policy) => policy.is_some_and(|policy| policy.active_at(stopped_at_ms)),
        Err(_) => true,
    };
    if covered {
        LimitRecovery::Undecided
    } else {
        LimitRecovery::LeavesStopped
    }
}

/// When this host's usage readings say the login's used-up window resets.
async fn used_up_until(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    profile: &AgentExecutionProfileV1,
) -> Option<i64> {
    state
        .credential_profiles
        .observe_used_up_limit_reset(provider_id, profile, now_ms().ok()?)
        .await
}
