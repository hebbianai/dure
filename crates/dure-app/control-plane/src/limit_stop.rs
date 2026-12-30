//! An Agent stopped at its provider's usage or rate limit (#2672): when the
//! limit resets, and what account recovery does about the stop.
//!
//! Both are recorded elsewhere: a chat Agent's failed turn and the reset its
//! provider named are in its conversation, a terminal Agent's failure is its
//! Host's, recovery's decision is its attempt, and this host's usage readings
//! say when a used-up window resets. This is the one place that reads them
//! together, for whoever tells a person or an agent about the stop.

use dure_app::{
    AccountRecoveryCauseV1, AgentExecutionProfileV1, AgentIdV1, AgentInteractionProfileV1,
    AgentNativeRecoveryContinuationV1, AgentRecoveryAttemptV1, AgentRecoveryStore as _,
    AgentRuntimeSelectionV1, AgentRuntimeTransitionStore as _, AgentTimelinePageV1,
    AgentTimelineStore as _, AgentTurnFailureReasonV1, DomainStoreErrorV1, ProviderIdV1,
    ProviderRecoveryStore as _,
};

use crate::agent_conversation_outcome::read_tail;
use crate::agent_recovery::DialogDecisionV1;
use crate::agent_runtime_transition_apply::{native::waiting_limit, terminal_conversation};
use crate::hmux_session_inspection::{AgentRuntimeState, HmuxSessionInspection};
use crate::provider_login_observation::LaunchLimit;
use crate::{ServiceState, utc_minute};

pub(crate) struct LimitReading {
    pub(crate) stop: LimitStop,
    pub(crate) window: Option<LaunchLimit>,
    pub(crate) provider: ProviderIdV1,
    pub(crate) login: AgentExecutionProfileV1,
}

impl LimitReading {
    fn new(
        provider: &ProviderIdV1,
        login: &AgentExecutionProfileV1,
        recovery: LimitRecovery,
        reported: Option<i64>,
        window: Option<LaunchLimit>,
    ) -> Self {
        let resets_at_ms = reported.or_else(|| window.as_ref().map(|limit| limit.resets_at_ms));
        Self {
            stop: LimitStop {
                resets_at_ms,
                recovery,
            },
            window: window.filter(|limit| Some(limit.resets_at_ms) == resets_at_ms),
            provider: provider.clone(),
            login: login.clone(),
        }
    }
}

/// How long recovery gets to say what it does with a new stop. It decides
/// as soon as it sees one: a chat's at once, a terminal's within a Host pass.
const DECIDES_WITHIN_MS: i64 = 30 * 1_000;
/// How long a usage reading that names the reset may take: two of the app's.
const READS_WITHIN_MS: i64 = 30 * 60 * 1_000;
/// How long a move to another account may take before the stop is news.
const MOVES_WITHIN_MS: i64 = 10 * 60 * 1_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LimitStop {
    /// When the limit resets, as the provider named it for the failed turn,
    /// or this host's usage readings do. `None` when neither says, and for
    /// an Agent that runs on another account now.
    pub(crate) resets_at_ms: Option<i64>,
    pub(crate) recovery: LimitRecovery,
}

/// What becomes of the stopped Agent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LimitRecovery {
    /// Recovery has not said yet.
    Undecided,
    /// Recovery waits for a usage reading that says when the limit resets.
    AwaitsReading,
    /// Recovery is moving it to another account, or sending its turn again.
    Underway,
    /// Recovery continues it on the same account then.
    ContinuesAt(i64),
    /// Recovery does not continue it.
    LeavesStopped,
    /// It runs on another account since, where that limit does not hold, and
    /// waits for work.
    OnAnotherAccount,
}

impl LimitStop {
    /// What the Agent did, after its name.
    pub(crate) const PHRASE: &str = "stopped at its provider's limit";

    /// Whether the stop, first seen at `since_ms`, is no news yet: until
    /// recovery settles it, the Agent may go on by itself within moments.
    pub(crate) fn is_settling(&self, since_ms: i64, now_ms: i64) -> bool {
        let within = match self.recovery {
            LimitRecovery::Undecided => DECIDES_WITHIN_MS,
            LimitRecovery::AwaitsReading => READS_WITHIN_MS,
            LimitRecovery::Underway => MOVES_WITHIN_MS,
            LimitRecovery::ContinuesAt(_)
            | LimitRecovery::LeavesStopped
            | LimitRecovery::OnAnotherAccount => return false,
        };
        now_ms.saturating_sub(since_ms) < within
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
            LimitRecovery::LeavesStopped => format!(
                "{reset} Account recovery does not continue it, and the reset alone does not start it again."
            ),
            LimitRecovery::OnAnotherAccount => {
                "It runs on another account since, and waits for work there.".to_owned()
            }
            LimitRecovery::AwaitsReading => format!(
                "{reset} Account recovery continues it by itself once a usage reading says so."
            ),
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
    now_ms: i64,
) -> Result<Option<LimitStop>, DomainStoreErrorV1> {
    if let Some(host) = host {
        let (Some(shown), Some(selection)) = (
            host.agent_runtime_state.as_ref(),
            state.store.agent_runtime_selection(agent_id).await?,
        ) else {
            return Ok(None);
        };
        return Ok(
            terminal_reading(state, &selection, &host.terminal_epoch, shown, now_ms)
                .await?
                .map(|reading| reading.stop),
        );
    }
    let Some(binding) = state.store.agent_interaction_for_agent(agent_id).await? else {
        return Ok(None);
    };
    match read_tail(&state.store, &binding, 1).await? {
        Some(page) => chat_limit_stop(state, &page, now_ms).await,
        None => Ok(None),
    }
}

/// The limit the last turn of a chat conversation stopped at.
async fn chat_limit_stop(
    state: &ServiceState,
    page: &AgentTimelinePageV1,
    now_ms: i64,
) -> Result<Option<LimitStop>, DomainStoreErrorV1> {
    Ok(chat_reading(state, page, now_ms)
        .await?
        .map(|reading| reading.stop))
}

pub(crate) async fn chat_reading(
    state: &ServiceState,
    page: &AgentTimelinePageV1,
    now_ms: i64,
) -> Result<Option<LimitReading>, DomainStoreErrorV1> {
    let Some(failure) = page
        .latest_failure
        .as_ref()
        .filter(|failure| is_limit(failure.reason))
    else {
        return Ok(None);
    };
    let binding = &page.binding;
    let recovery = match page
        .recovery
        .as_ref()
        .filter(|attempt| attempt.failure_item_id == failure.item_id)
    {
        // Sending the turn again starts a newer one, so recovery has not
        // begun while the failed turn is still the last.
        Some(attempt) => attempted(
            attempt.stopped.is_some(),
            false,
            crate::agent_recovery::other_reset::goes_on_at(
                state,
                &binding.agent_id,
                &attempt.attempt_id,
                attempt.resume_at_ms,
                now_ms,
            ),
        ),
        None if crate::agent_recovery::awaits_quota_reading(state, &binding.agent_id, now_ms)
            .await
            .unwrap_or(false) =>
        {
            LimitRecovery::AwaitsReading
        }
        None => {
            unattempted(
                state,
                &binding.provider_id,
                failure.created_at_ms,
                |policy, at| {
                    policy.active_at(at)
                        || policy.goes_on_at(AgentInteractionProfileV1::StructuredProtocol, at)
                },
            )
            .await?
        }
    };
    // The failed turn stays the last one when the conversation moves to
    // another account, and that account's limit is not known from it.
    let selection = state
        .store
        .agent_runtime_selection(&binding.agent_id)
        .await?;
    if let Some(current) = &selection
        && changed_account(state, current, failure.created_at_ms).await?
    {
        let recovery = match recovery {
            LimitRecovery::Underway => recovery,
            _ => LimitRecovery::OnAnotherAccount,
        };
        return Ok(Some(LimitReading::new(
            &binding.provider_id,
            &binding.execution_profile,
            recovery,
            None,
            None,
        )));
    }
    let reported = state.store.reported_limit_reset(binding, failure).await?;
    let model = selection
        .as_ref()
        .and_then(|s| s.model.as_ref())
        .map(|m| m.as_str());
    let window = state
        .credential_profiles
        .observe_profile_login(&binding.provider_id, &binding.execution_profile, now_ms)
        .await
        .and_then(|login| login.launch_limit(model, now_ms));
    Ok(Some(LimitReading::new(
        &binding.provider_id,
        &binding.execution_profile,
        recovery,
        reported,
        window,
    )))
}

/// Read the Host observation already in hand, including unsent text at the prompt.
pub(crate) async fn terminal_reading(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    epoch: &str,
    shown: &AgentRuntimeState,
    now_ms: i64,
) -> Result<Option<LimitReading>, DomainStoreErrorV1> {
    let attempt = state
        .store
        .agent_recovery_attempts(&selection.agent_id)
        .await?
        .into_iter()
        .rev()
        .find_map(|attempt| match attempt {
            AgentRecoveryAttemptV1::Native(record)
                if record.native_failure.terminal_epoch == epoch
                    && Some(record.native_failure.attention_id.as_str())
                        == shown.attention_id() =>
            {
                Some(record)
            }
            _ => None,
        });
    let dialog_limit = shown
        .terminal_dialog()
        .filter(|_| {
            dure_provider_profile::transcript::writes_api_errors(selection.provider_id.as_str())
        })
        .and_then(|att| {
            match state
                .native_limits
                .dialog_decision(&selection.agent_id, epoch, att, now_ms)
            {
                DialogDecisionV1::Confirmed {
                    models,
                    resets_at_ms,
                } => Some((models, resets_at_ms)),
                DialogDecisionV1::NotALimit | DialogDecisionV1::Pending => None,
            }
        });
    let login = state
        .credential_profiles
        .observe_profile_login(&selection.provider_id, &selection.execution_profile, now_ms)
        .await;
    let window = match &login {
        Some(login) => {
            // Prefer `limit_dialog`'s model; otherwise resolve the running model.
            if let Some(model) = dialog_limit
                .as_ref()
                .and_then(|(models, _)| models.as_deref())
            {
                login.launch_limit(Some(model), now_ms)
            } else {
                let conversation = terminal_conversation(state, selection).await;
                waiting_limit(state, login, selection, conversation.as_deref(), now_ms).await
            }
        }
        None => None,
    };
    if !shown
        .turn_failure()
        .or_else(|| Some(attempt.as_ref()?.native_failure.reason))
        .or_else(|| {
            dialog_limit
                .as_ref()
                .map(|_| AgentTurnFailureReasonV1::UsageLimit)
        })
        .or_else(|| {
            shown.settled_untyped_error()?;
            window
                .as_ref()?
                .scope
                .as_ref()
                .map(|_| AgentTurnFailureReasonV1::UsageLimit)
        })
        .is_some_and(is_limit)
    {
        return Ok(None);
    }
    let recovery = match &attempt {
        Some(attempt) => attempted(
            attempt.stopped.is_some(),
            attempt.continuation != AgentNativeRecoveryContinuationV1::NotStarted,
            crate::agent_recovery::other_reset::goes_on_at(
                state,
                &attempt.agent_id,
                &attempt.attempt_id,
                attempt.resume_at_ms.filter(|_| attempt.target.is_none()),
                now_ms,
            ),
        ),
        None => {
            let since = shown
                .attention_since_unix_ms()
                .and_then(|since| i64::try_from(since).ok());
            let unattempted = unattempted(state, &selection.provider_id, now_ms, |policy, at| {
                policy.active_at(at)
                    || since.is_some_and(|since| {
                        policy.goes_on_at(AgentInteractionProfileV1::NativeCli, since)
                    })
            })
            .await?;
            // Recovery active + Claude dialog confirmed without usage reading yet.
            if unattempted == LimitRecovery::Undecided
                && matches!(dialog_limit, Some((_, None)))
                && window.is_none()
            {
                LimitRecovery::AwaitsReading
            } else {
                unattempted
            }
        }
    };
    // The reset recovery waits for, or what `limit_dialog` read for a Claude dialog.
    let awaited = match recovery {
        LimitRecovery::ContinuesAt(_) => {
            attempt.and_then(|attempt| attempt.native_failure.limit_resets_at_ms)
        }
        _ => dialog_limit.and_then(|(_, resets_at_ms)| resets_at_ms),
    };
    Ok(Some(LimitReading::new(
        &selection.provider_id,
        &selection.execution_profile,
        recovery,
        awaited,
        window,
    )))
}

pub(crate) fn is_limit(reason: AgentTurnFailureReasonV1) -> bool {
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
/// take up one its provider's policy `covers` since it happened.
async fn unattempted(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    stopped_at_ms: i64,
    covers: impl FnOnce(&dure_app::ProviderRecoveryPolicyV1, i64) -> bool,
) -> Result<LimitRecovery, DomainStoreErrorV1> {
    let policy = state.store.provider_recovery_policy(provider_id).await?;
    Ok(
        if policy.is_some_and(|policy| covers(&policy, stopped_at_ms)) {
            LimitRecovery::Undecided
        } else {
            LimitRecovery::LeavesStopped
        },
    )
}

/// Whether the Agent runs on another account than it did at `at_ms`, by the
/// runtime transitions committed since.
async fn changed_account(
    state: &ServiceState,
    current: &AgentRuntimeSelectionV1,
    at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let mut then = current.clone();
    while then.updated_at_ms > at_ms {
        let Some(operation_id) = &then.selected_by_operation_id else {
            break;
        };
        let Some(transition) = state.store.agent_runtime_transition(operation_id).await? else {
            break;
        };
        then = transition.intent.source;
    }
    Ok(then.execution_profile.reference_id() != current.execution_profile.reference_id())
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    /// A stop is news at once when what becomes of it is known, and after a
    /// while when it is not: recovery that never settles one silences nobody.
    #[test]
    fn only_a_stop_recovery_may_still_continue_is_no_news_for_a_while() {
        for (recovery, within_ms) in [
            (LimitRecovery::Undecided, DECIDES_WITHIN_MS),
            (LimitRecovery::AwaitsReading, READS_WITHIN_MS),
            (LimitRecovery::Underway, MOVES_WITHIN_MS),
            (LimitRecovery::ContinuesAt(9_000), 0),
            (LimitRecovery::LeavesStopped, 0),
            (LimitRecovery::OnAnotherAccount, 0),
        ] {
            let stop = LimitStop {
                resets_at_ms: None,
                recovery,
            };
            assert_eq!(stop.is_settling(1_000, 1_000), within_ms > 0, "{stop:?}");
            assert!(!stop.is_settling(1_000, 1_000 + within_ms), "{stop:?}");
            if within_ms > 0 {
                assert!(stop.is_settling(1_000, 999 + within_ms), "{stop:?}");
            }
        }
    }
}
