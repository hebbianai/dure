//! Automatic account recovery over the existing runtime and conversation owners.
//!
//! One owner serves both runtime modes. A Chat Agent's failure is its
//! timeline's failed turn, and recovery retries that turn on the next account.
//! A native terminal Agent's failure is the turn its Hmux Host saw settle on a
//! typed limit failure, or the sign-in gate its Host saw it stop at; recovery
//! moves the same conversation to the next account in the terminal, or with
//! no account waits for a limit's reported reset, and sends it one fixed
//! prompt to continue.
//!
//! A provider that reports its quotas per group of models (agy, #1925) ends
//! a turn its group ran out on with an error that names no reason. The
//! account's usage reading decides whether it was that limit, and when the
//! group runs again: then the agent waits on its own account, since its
//! conversation cannot move, or with recovery off its limit is shown until
//! the group runs again. Its Chat names the limit but no reset, which the
//! same reading gives.
//!
//! A turn that a passing fault cut off needs no other account and no policy:
//! the same terminal goes on after a short wait (`passing_fault`).

mod limit_episodes;
mod native_scan;
pub(crate) mod other_reset;
pub(crate) mod passing_fault;
mod target_wait;

pub(crate) use limit_episodes::{AgentLimitReachedV1, DialogDecisionV1, LimitEpisodes};
#[cfg(test)]
pub(crate) use limit_episodes::{LimitDecisionV1, ReachedRefreshV1};
#[cfg(not(test))]
use limit_episodes::{LimitDecisionV1, ReachedRefreshV1};
pub(crate) use native_scan::NativeFailures;
#[cfg(test)]
pub(crate) use native_scan::scan;
pub(crate) use target_wait::TargetWatches;
use target_wait::{TargetFacts, TargetStep};

use crate::provider_login_observation::shown_limit_scope;

use dure_app::{
    AccountRecoveryCauseV1, AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1,
    AgentFailureObservationV1, AgentGoOnWindowV1, AgentIdV1, AgentInteractionProfileV1,
    AgentNativeFailureObservationV1, AgentNativeRecoveryContinuationV1,
    AgentNativeRecoveryRecordV1, AgentNativeTurnFailureV1, AgentQueuedTurnStore,
    AgentRecoveryAttemptV1, AgentRecoveryRecordV1, AgentRecoverySetAsideV1, AgentRecoveryStopV1,
    AgentRecoveryStore, AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1,
    AgentRuntimeSourceStopPolicyV1, AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStateV1,
    AgentRuntimeTransitionStore, AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1,
    AgentTimelineReadV1, AgentTimelineStore, AgentTurnEffectStateV1, AgentTurnFailureReasonV1,
    OperationIdV1, ProviderCredentialProfileStore, ProviderIdV1, ProviderOrganizationV1,
    ProviderRecoveryStore, RuntimeKindIdV1, WorkflowPromptDeliveryIntentV1,
    WorkflowPromptDeliveryRequestV1, WorkflowSessionGenerationV1,
};

use dure_provider_profile::transcript::writes_api_errors;

use crate::agent_conversation_api::AgentConversationApiErrorV1;
use crate::agent_runtime_projection::{AgentRuntimeObservedV1, read_locked};
use crate::agent_runtime_stop_boundary::KeptCause;
use crate::agent_runtime_transition_apply::left_work;
use crate::agent_runtime_transition_apply::source_background_work::{
    RestartGap, cut_off_workflows, dropped_wakeup, last_turn_finished_at,
    only_scheduled_turns_since, session_continuation_addons,
};
use crate::agent_runtime_transition_apply::{self, AgentRuntimeTransitionApplyBodyV1};
use crate::hmux_session_inspection::{
    AgentBusyReason, HmuxSessionInspection, HmuxSessionInspectionFailure,
};
use crate::provider_credential_profile::ProviderCredentialProfileErrorV1;
use crate::{ServiceState, authority_stop_fence, now_ms, query_hmux_for_runtime_transition};

/// The one prompt a native Agent receives after its conversation moved to
/// another account: why it moved, which account and organization it left and
/// which it runs on now, then what did not carry over, the restart gap, any
/// cut-off workflows, and any dropped wakeup (#2662, #4645). Fixed text around
/// the person's names for the accounts and the provider's for the
/// organizations, each on one quoted line, and the wakeup's own call, so it
/// never carries other provider output.
fn native_continuation(
    cause: Option<AccountRecoveryCauseV1>,
    moved: &AccountMoveV1,
    addons: &str,
    shares_parent_account: bool,
) -> String {
    let mut prompt = format!(
        "{} Dure moved this conversation from {} to {}; continue where you left off. \
        {ACCOUNT_MOVE_ENDED}{addons}",
        dure_app::turn_stopped_by(cause),
        moved.from,
        moved.to,
    );
    if shares_parent_account {
        prompt.push(' ');
        prompt.push_str(dure_app_sqlite::SqliteDomainStore::PARENT_ACCOUNT_NOTICE);
    }
    prompt
}

/// The two sides of an account move, as a person reads them.
struct AccountMoveV1 {
    from: MovedAccountV1,
    to: MovedAccountV1,
}

/// One side of an account move: the person's name for the account and the
/// organization its provider reports, when it reports one.
#[derive(Debug, serde::Serialize)]
pub(crate) struct MovedAccountV1 {
    name: String,
    organization: Option<ProviderOrganizationV1>,
}

/// One move recovery made for an Agent, as `agent_recovery.read` lists it: the
/// attempt, the failed Chat item it answered (none for a terminal Agent) and
/// both accounts with their organizations as this host observes them now.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentRecoveryMoveV1 {
    attempt_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure_item_id: Option<dure_app::AgentTimelineItemIdV1>,
    from: MovedAccountV1,
    to: MovedAccountV1,
}

/// The most moves `agent_recovery.read` lists, newest kept.
const MAX_LISTED_MOVES: usize = 20;

/// Every move recovery made for the Agent, oldest first: each attempt whose
/// runtime switch to its target committed, whatever happened after it.
pub(crate) async fn agent_recovery_moves(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Vec<AgentRecoveryMoveV1>, &'static str> {
    let attempts = state
        .store
        .agent_recovery_attempts(agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    let observed_at_ms = now_ms().map_err(|_| "agent_recovery_clock_unavailable")?;
    let mut moves = Vec::new();
    for attempt in &attempts {
        let Some(target) = attempt.target() else {
            continue;
        };
        let operation_id = attempt
            .runtime_operation_id()
            .map_err(|_| "agent_recovery_identity_invalid")?;
        let committed = state
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .map_err(|_| "agent_recovery_store_failed")?
            .is_some_and(|transition| transition.state == AgentRuntimeTransitionStateV1::Committed);
        if !committed {
            continue;
        }
        moves.push(AgentRecoveryMoveV1 {
            attempt_id: attempt.attempt_id().to_owned(),
            failure_item_id: match attempt {
                AgentRecoveryAttemptV1::Conversation(record) => {
                    Some(record.failure.item_id.clone())
                }
                AgentRecoveryAttemptV1::Native(_) => None,
            },
            from: moved_account(
                state,
                attempt.provider_id(),
                attempt.source_execution_profile(),
                observed_at_ms,
            )
            .await?,
            to: moved_account(
                state,
                &target.profile.provider_id,
                &target.execution_profile(),
                observed_at_ms,
            )
            .await?,
        });
    }
    let skipped = moves.len().saturating_sub(MAX_LISTED_MOVES);
    moves.drain(..skipped);
    Ok(moves)
}

/// Longest name a move shows for an account or an organization.
const MAX_MOVED_NAME_CHARS: usize = 80;

/// A name on one line, without quotes of its own, so a sentence can quote it.
pub(crate) fn shown_name(name: &str) -> String {
    name.chars()
        .map(|character| match character {
            '"' => '\'',
            character if character.is_control() => ' ',
            character => character,
        })
        .take(MAX_MOVED_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_owned()
}

impl std::fmt::Display for MovedAccountV1 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "account \"{}\"", shown_name(&self.name))?;
        match &self.organization {
            Some(organization) => write!(
                formatter,
                " (organization \"{}\")",
                shown_name(organization.name.as_deref().unwrap_or(&organization.id))
            ),
            None => formatter.write_str(" (organization not known)"),
        }
    }
}

/// How a move names one login: the name the recovery policy gives its
/// account, else its account ID, or the provider's default login, with the
/// organization this host observes for it.
async fn moved_account(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    observed_at_ms: i64,
) -> Result<MovedAccountV1, &'static str> {
    let name = account_name(&state.store, provider_id, login)
        .await?
        .unwrap_or_else(|| login.reference_id().unwrap_or("default").to_owned());
    Ok(MovedAccountV1 {
        name,
        organization: state
            .credential_profiles
            .observe_organization(provider_id, login, observed_at_ms)
            .await,
    })
}

/// The human-readable name for `login` on `provider_id`: the stored account
/// name, else the policy name, else its reference ID or `"default"`, sanitized
/// for one-line display.
pub(crate) async fn display_account_name(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
) -> String {
    let raw = account_name(&state.store, provider_id, login)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| login.reference_id().unwrap_or("default").to_owned());
    shown_name(&raw)
}

/// Observes provider account identities for every provider whose recovery
/// policy currently names recovery groups. Providers without groups perform
/// no filesystem reads.
pub(crate) async fn observe_grouped_provider_identities(
    state: &ServiceState,
    observed_at_ms: i64,
) -> std::collections::HashMap<ProviderIdV1, dure_app::ProviderRecoveryAccountIdentitiesV1> {
    let mut by_provider = std::collections::HashMap::new();
    for provider_id in state.agent_providers.provider_ids() {
        let Ok(Some(policy)) = state.store.provider_recovery_policy(provider_id).await else {
            continue;
        };
        if policy.groups.is_empty() {
            continue;
        }
        let Ok(registered) = state.store.provider_credential_profiles(provider_id).await else {
            continue;
        };
        let identities = state
            .credential_profiles
            .observe_group_identities(provider_id, &registered, &policy, observed_at_ms)
            .await;
        by_provider.insert(provider_id.clone(), identities);
    }
    by_provider
}

/// Reads both `held` and `heldDetail` for `attempt_id`, observing provider
/// account identities at most once and only for the attempt's own provider.
pub(crate) async fn agent_recovery_held_and_detail(
    state: &ServiceState,
    attempt_id: &str,
    observed_at_ms: i64,
) -> Result<
    (
        Option<dure_app::AgentRecoveryHoldV1>,
        Option<dure_app::AgentRecoveryHeldDetailV1>,
    ),
    &'static str,
> {
    let Some(attempt) = state
        .store
        .agent_recovery(attempt_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?
    else {
        return Ok((None, None));
    };
    let provider_id = attempt.provider_id();
    let policy = state
        .store
        .provider_recovery_policy(provider_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?
        .filter(|policy| policy.enabled && !policy.groups.is_empty());
    let registered = if policy.is_some() {
        state
            .store
            .provider_credential_profiles(provider_id)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let source = attempt.source_login();
    let source_obs = if policy.is_some() {
        state
            .credential_profiles
            .observe_profile_login(provider_id, &source, observed_at_ms)
            .await
            .unwrap_or_default()
    } else {
        Default::default()
    };
    let identities = match &policy {
        Some(policy) => {
            let mut identities = state
                .credential_profiles
                .observe_group_identities(provider_id, &registered, policy, observed_at_ms)
                .await;
            identities.insert_login(&source, source_obs.group_identity.as_deref());
            identities
        }
        None => dure_app::ProviderRecoveryAccountIdentitiesV1::default(),
    };
    let mut by_provider = std::collections::HashMap::new();
    if policy.is_some() {
        by_provider.insert(provider_id.clone(), identities.clone());
    }
    let held = state
        .store
        .agent_recovery_held_with(attempt_id, &by_provider)
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    // When the Agent's project has a restricted account set, that set replaces
    // recovery groups and same-organization rules.
    if let Ok(project_set) =
        crate::project_accounts::effective_set_for_agent(state, attempt.agent_id()).await
        && project_set.needs_check()
    {
        let resolved = crate::project_accounts::recovery_hold_for_attempt(
            state,
            &attempt,
            held,
            observed_at_ms,
        )
        .await;
        if project_set.is_restricted() || resolved != held {
            return Ok((resolved, None));
        }
    }
    if attempt.target().is_some()
        || matches!(attempt.stopped(), Some(AgentRecoveryStopV1::Superseded))
        || matches!(
            held,
            Some(dure_app::AgentRecoveryHoldV1::Pinned | dure_app::AgentRecoveryHoldV1::Unlisted)
        )
    {
        return Ok((held, None));
    }
    let Some(policy) = policy else {
        return Ok((held, None));
    };
    let source_name = display_account_name(state, provider_id, &source).await;
    let mut refused = Vec::new();
    for profile in attempt.other_organization_targets() {
        let target = profile.execution_profile();
        if !policy.group_allows(&registered, &identities, &source, &target) {
            let target_name = display_account_name(state, provider_id, &target).await;
            refused.push(dure_app::AgentRecoveryRefusedTargetV1 {
                reason: dure_app::outside_group_refusal(&target_name, &source_name),
                account: target_name,
            });
        }
    }
    let mates = policy.group_mates(&source, &registered, &identities);
    let mut group_accounts = Vec::with_capacity(mates.len());
    if !mates.is_empty() {
        let model = target_model(state, attempt.agent_id()).await?;
        let model = model.as_deref();
        let signed_out_reports = state
            .store
            .provider_recovery_signed_out(provider_id)
            .await
            .unwrap_or_default();
        let exhausted_reports = state
            .store
            .provider_recovery_exhausted(provider_id, Some(observed_at_ms))
            .await
            .unwrap_or_default();
        let target_signed_out_stop = matches!(
            attempt.stopped(),
            Some(AgentRecoveryStopV1::Failed { code })
                if code == "agent_recovery_target_signed_out"
        );
        for mate_id in mates {
            let mate_login = if mate_id == dure_app::PROVIDER_DEFAULT_ACCOUNT_ID_V1 {
                AgentExecutionProfileV1::ProviderDefault
            } else {
                let generation = registered
                    .iter()
                    .find(|profile| profile.reference_id == mate_id)
                    .map(|profile| profile.credential_generation.clone());
                AgentExecutionProfileV1::CredentialReference {
                    reference_id: mate_id.clone(),
                    credential_generation: generation,
                }
            };
            let mate_name = display_account_name(state, provider_id, &mate_login).await;
            let needs = if !policy.is_account_listed(&mate_id, &registered, &identities) {
                dure_app::AgentRecoveryGroupAccountNeedV1::NotListed
            } else {
                let mate_obs = state
                    .credential_profiles
                    .observe_profile_login(provider_id, &mate_login, observed_at_ms)
                    .await;
                let latest_reading_ms = mate_obs
                    .as_ref()
                    .and_then(|obs| obs.limit_reading().map(|(_, at)| at));
                let reported_signed_out = signed_out_reports.iter().any(|report| {
                    report.profile.is_login(&mate_login)
                        && latest_reading_ms.is_none_or(|at| report.signed_out_at_ms >= at)
                });
                let reported_exhausted = exhausted_reports
                    .iter()
                    .any(|profile| profile.is_login(&mate_login));
                let claude_missing_login = provider_id.as_str() == "claude"
                    && mate_obs.as_ref().is_some_and(|obs| obs.account.is_none());
                let unusable = attempt
                    .unusable_targets()
                    .iter()
                    .any(|profile| profile.is_login(&mate_login));
                if mate_obs
                    .as_ref()
                    .is_some_and(|obs| obs.signed_in == Some(false))
                    || reported_signed_out
                    || claude_missing_login
                {
                    dure_app::AgentRecoveryGroupAccountNeedV1::SignedOut
                } else if mate_obs
                    .as_ref()
                    .is_some_and(|obs| obs.account.is_some() && obs.account == source_obs.account)
                {
                    dure_app::AgentRecoveryGroupAccountNeedV1::SameLogin
                } else if reported_exhausted
                    || mate_obs.as_ref().is_some_and(|obs| {
                        obs.exhausted_for_model(model)
                            || obs.launch_limit(model, observed_at_ms).is_some()
                    })
                {
                    dure_app::AgentRecoveryGroupAccountNeedV1::Full
                } else if unusable && target_signed_out_stop {
                    dure_app::AgentRecoveryGroupAccountNeedV1::SignedOut
                } else if unusable {
                    dure_app::AgentRecoveryGroupAccountNeedV1::Full
                } else {
                    dure_app::AgentRecoveryGroupAccountNeedV1::Available
                }
            };
            group_accounts.push(dure_app::AgentRecoveryGroupAccountStatusV1 {
                account_id: mate_id,
                account: mate_name,
                needs,
            });
        }
    }
    if refused.is_empty() && group_accounts.is_empty() {
        return Ok((held, None));
    }
    Ok((
        held,
        Some(dure_app::AgentRecoveryHeldDetailV1 {
            account: source_name,
            refused,
            group_accounts,
        }),
    ))
}

pub(crate) async fn account_name(
    store: &dure_app_sqlite::SqliteDomainStore,
    provider_id: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
) -> Result<Option<String>, &'static str> {
    let names = match login {
        AgentExecutionProfileV1::CredentialReference {
            credential_generation: Some(_),
            ..
        } => store
            .provider_account_names(provider_id)
            .await
            .map_err(|_| "agent_recovery_store_failed")?,
        _ => Vec::new(),
    };
    if let Some(found) = dure_app::resolve_account_name(&names, None, login) {
        return Ok(Some(found));
    }
    let policy = store
        .provider_recovery_policy(provider_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    Ok(dure_app::resolve_account_name(
        &names,
        policy.as_ref(),
        login,
    ))
}

/// What a move or restart on a new sign-in doesn't carry over, so the resumed
/// conversation neither waits for work of the last session nor assumes a
/// setting that did not carry. A script among that work may run on by itself,
/// which the notice's end says ([`left_work::LeftWork`], #4681). The account
/// profiles share the provider's session records, so the paths the
/// conversation was given stay valid. Claude Code brings scheduled prompts
/// back on resume but not a pending wakeup (#1387).
macro_rules! session_ended_sentence {
    ($noun:literal) => {
        concat!(
            "The ",
            $noun,
            " started a new session, which does not take over what the previous one still ran \
            in the background (background commands, subagents, workflows). A wakeup it had set for \
            itself is gone, and settings switched on for that session alone are off. Its files, \
            including transcripts, stay readable at the paths you were given; check what that work \
            finished before you start the rest again. Prompts you had scheduled for later may \
            have come back: list them before you schedule any again."
        )
    };
}

pub(crate) const ACCOUNT_MOVE_ENDED: &str = session_ended_sentence!("move");
pub(crate) const SESSION_RESTART_ENDED: &str = session_ended_sentence!("restart");

/// The one prompt a native Agent receives in the same terminal once the limit
/// that stopped it has reset.
const NATIVE_RESET_CONTINUATION: &str = "Your previous turn stopped at a usage limit, which has \
    now reset; continue where you left off.";

/// How long the resumed conversation has to become ready for its prompt
/// after the account switch committed, unless it waits for a person.
const NATIVE_TARGET_READY_TIMEOUT_MS: i64 = 120_000;

/// When recovery looks again at a terminal whose Host answered too late.
const HOST_RECHECK_MS: i64 = 15_000;

/// How often one attempt tries again after text typed just before its stop.
const MAX_KEPT_FOR_TEXT: u32 = 20;

/// What automatic recovery holds for an Agent after one step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AgentRecoveryHoldV1 {
    /// No recovery owns the conversation's next turn.
    Released,
    /// Recovery owns the next turn: a switch or send is underway or retained.
    Owned,
    /// Recovery owns the next turn and sends it on the same account at this
    /// Unix millisecond, once the provider's limit has reset.
    WaitsUntil(i64),
}

impl AgentRecoveryHoldV1 {
    pub(crate) fn owns(self) -> bool {
        self != Self::Released
    }
}

async fn stop(
    state: &ServiceState,
    record: &AgentRecoveryAttemptV1,
    reason: AgentRecoveryStopV1,
) -> Result<AgentRecoveryHoldV1, &'static str> {
    let stopped = state
        .store
        .stop_agent_recovery(record.attempt_id(), &reason)
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    stopped_result(stopped.stopped())
}

fn stopped_result(
    reason: Option<&AgentRecoveryStopV1>,
) -> Result<AgentRecoveryHoldV1, &'static str> {
    match reason {
        Some(AgentRecoveryStopV1::Exhausted) => Err("agent_recovery_accounts_exhausted"),
        // A person's choice is no failure.
        Some(AgentRecoveryStopV1::Failed { code })
            if code == dure_app::AGENT_RECOVERY_LEFT_STOPPED_V1 =>
        {
            Ok(AgentRecoveryHoldV1::Released)
        }
        Some(AgentRecoveryStopV1::Failed { .. }) => Err("agent_recovery_failed"),
        Some(AgentRecoveryStopV1::Superseded) | None => Ok(AgentRecoveryHoldV1::Released),
    }
}

fn project_accounts_recovery_error(error: crate::BackendDispatchError) -> &'static str {
    if error.code == dure_app::PROJECT_ACCOUNTS_UNREADABLE_CODE_V1 {
        dure_app::PROJECT_ACCOUNTS_UNREADABLE_CODE_V1
    } else {
        "agent_recovery_store_failed"
    }
}

/// Whether the provider's recovery policy (and any per-project allowed account
/// set) still covers this failure and still permits the attempt's plan: its
/// target account, or continuing on the same account after the reported reset.
async fn policy_allows(
    state: &ServiceState,
    record: &AgentRecoveryAttemptV1,
) -> Result<bool, &'static str> {
    if record.repairs_passing_fault() {
        return Ok(true);
    }
    let observed_at_ms = now_ms().map_err(|_| "agent_recovery_clock_unavailable")?;
    let (project_set, effective_policy) =
        crate::project_accounts::effective_recovery_policy_for_agent(
            state,
            record.agent_id(),
            record.provider_id(),
            observed_at_ms,
        )
        .await
        .map_err(project_accounts_recovery_error)?;
    let policy = match effective_policy {
        Some(policy) => Some(policy),
        None if project_set.needs_check() => None,
        None => state
            .store
            .provider_recovery_policy(record.provider_id())
            .await
            .map_err(|_| "agent_recovery_store_failed")?,
    };
    Ok(policy.as_ref().is_some_and(|policy| {
        crate::project_accounts::attempt_permitted_by(record, policy, &project_set)
    }))
}

/// Whether the attempt holds another provider's account that its person no
/// longer allows, while the policy still covers the failure in its own way:
/// the Agent then waits or moves as it would have without that permission.
async fn other_provider_withdrawn(
    state: &ServiceState,
    record: &AgentRecoveryAttemptV1,
) -> Result<bool, &'static str> {
    if record.other_provider().is_none() {
        return Ok(false);
    }
    let observed_at_ms = now_ms().map_err(|_| "agent_recovery_clock_unavailable")?;
    let (project_set, effective_policy) =
        crate::project_accounts::effective_recovery_policy_for_agent(
            state,
            record.agent_id(),
            record.provider_id(),
            observed_at_ms,
        )
        .await
        .map_err(project_accounts_recovery_error)?;
    let policy = match effective_policy {
        Some(policy) => Some(policy),
        None if project_set.needs_check() => None,
        None => state
            .store
            .provider_recovery_policy(record.provider_id())
            .await
            .map_err(|_| "agent_recovery_store_failed")?,
    };
    Ok(policy.as_ref().is_some_and(|policy| {
        !crate::project_accounts::attempt_permitted_by(record, policy, &project_set)
            && policy.active_at(record.failure_created_at_ms())
    }))
}

/// Whether recovery would move the Agent to another account at a usage limit
/// it stops at from `at_ms` on: its provider's policy switches accounts, and
/// nothing keeps the Agent on its own (`AgentRecoveryHoldV1::kept`). Which
/// account, and whether one has room, only an attempt finds out. `None` when
/// the store cannot answer.
pub(crate) async fn moves_at_a_limit(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    provider_id: &ProviderIdV1,
    at_ms: i64,
) -> Option<bool> {
    let (project_set, effective_policy) =
        crate::project_accounts::effective_recovery_policy_for_agent(
            state,
            agent_id,
            provider_id,
            at_ms,
        )
        .await
        .ok()?;
    let policy = match effective_policy.as_ref() {
        Some(policy) => Some(policy.clone()),
        None if project_set.needs_check() => None,
        None => state
            .store
            .provider_recovery_policy(provider_id)
            .await
            .ok()?,
    };
    let Some(policy) = policy.filter(|policy| policy.enabled && policy.active_at(at_ms)) else {
        return Some(false);
    };
    if project_set.needs_check()
        && policy.accounts.is_empty()
        && policy.go_on_with.is_empty()
        && policy.terminals_go_on_with.is_empty()
    {
        return Some(false);
    }
    let kept = state
        .store
        .agent_recovery_kept_with_policy(
            agent_id,
            effective_policy
                .as_ref()
                .filter(|_| project_set.is_restricted()),
        )
        .await
        .ok()?;
    Some(kept.is_none())
}

pub(crate) fn switch_body(
    agent_id: &AgentIdV1,
    interaction: dure_app::AgentInteractionProfileV1,
    revision: i64,
    target: AgentExecutionProfileV1,
) -> AgentRuntimeTransitionApplyBodyV1 {
    AgentRuntimeTransitionApplyBodyV1 {
        schema_version: 1,
        agent_id: agent_id.clone(),
        target_interaction_profile: interaction,
        expected_source_revision: Some(revision),
        expected_operation_id: None,
        expected_journal_revision: None,
        source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
        only_if_ended: false,
        share_conversations: false,
        target_execution_profile: Some(target),
        target_launch_selection: None,
        target_provider_id: None,
    }
}

const REPAIR_REQUIRED: &str = "agent_runtime_repair_required";

/// A fresh login-wide reading can supersede an earlier sign-out or
/// limit report. Reconcile it before either launch or recovery ranks logins.
pub(crate) async fn observe_pool(
    state: &ServiceState,
    policy: &dure_app::ProviderRecoveryPolicyV1,
    source: (
        &dure_app::ProviderRecoveryPolicyV1,
        &AgentExecutionProfileV1,
    ),
    model: Option<&str>,
    observed_at_ms: i64,
    terminal: bool,
    project_set: &dure_app::EffectiveAccountSetV1,
) -> Result<crate::provider_credential_profile::RecoveryPoolObservationV1, &'static str> {
    let pool = state
        .credential_profiles
        .observe_recovery_pool(
            source,
            model,
            None,
            (policy, project_set),
            observed_at_ms,
            terminal,
        )
        .await?;
    for usage in &pool.usage {
        state
            .store
            .observe_provider_recovery_usage(usage)
            .await
            .map_err(|_| "agent_recovery_store_failed")?;
    }
    Ok(pool)
}

/// What a look at the accounts of other providers found.
#[derive(Default)]
struct GoOnLookV1 {
    set_aside: AgentRecoverySetAsideV1,
    rooms: Vec<dure_app::ProviderAccountRoomV1>,
    /// The accounts that are only used up.
    waits_on: Vec<dure_app::ProviderCredentialProfileV1>,
    /// When they reset.
    opens: Vec<other_reset::OtherResetV1>,
}

/// What this host observes about the accounts of other providers the Agent may
/// go on with (#2857): the ones it can't use, and the room of the rest. The
/// organization rule and both providers' groups hold as for every move, and an Agent no mode of the
/// provider fits, such as one in Plan, stays where it is. The model isn't
/// carried over, so the whole login's use counts.
async fn observe_go_on_accounts(
    state: &ServiceState,
    policy: &dure_app::ProviderRecoveryPolicyV1,
    record: &AgentRecoveryAttemptV1,
    selection: Option<&AgentRuntimeSelectionV1>,
    observed_at_ms: i64,
    project_set: &dure_app::EffectiveAccountSetV1,
) -> Result<GoOnLookV1, &'static str> {
    let GoOnLookV1 {
        mut set_aside,
        mut rooms,
        mut waits_on,
        mut opens,
    } = GoOnLookV1::default();
    let source = record.source_login();
    let view = record.source_interaction_profile();
    let provider_groups: Vec<Vec<dure_app::ProviderRecoveryAccountV1>> =
        if project_set.needs_check() {
            let mut by_provider: Vec<(ProviderIdV1, Vec<dure_app::ProviderRecoveryAccountV1>)> =
                Vec::new();
            for account in policy.goes_on_with(view) {
                if let Some((_, list)) = by_provider
                    .iter_mut()
                    .find(|(provider, _)| *provider == account.profile.provider_id)
                {
                    list.push(account.clone());
                } else {
                    by_provider.push((account.profile.provider_id.clone(), vec![account.clone()]));
                }
            }
            by_provider.into_iter().map(|(_, list)| list).collect()
        } else {
            state
                .store
                .go_on_accounts(policy, view)
                .await
                .map_err(|_| "agent_recovery_store_failed")?
        };
    // One in the cloud stays with the provider it was started with.
    let in_cloud = state.store.agent_runs_in_cloud(record.agent_id()).await;
    let in_cloud = in_cloud.map_err(|_| "agent_recovery_store_failed")?;
    for accounts in provider_groups {
        let provider_id = accounts[0].profile.provider_id.clone();
        for account in &accounts {
            let login = account.execution_profile();
            if in_cloud
                || !selection.is_some_and(|source| {
                    agent_runtime_transition_apply::takes_agent(state, source, &provider_id, &login)
                })
            {
                set_aside.used_up.push(account.profile.clone());
            }
        }
        // An account in a group of its own provider takes no Agent from another
        // (unless a project account set replaces groups).
        let groups = if project_set.is_restricted() {
            Vec::new()
        } else {
            state
                .store
                .provider_recovery_policy(&provider_id)
                .await
                .map_err(|_| "agent_recovery_store_failed")?
                .map(|own| own.groups)
                .unwrap_or_default()
        };
        let others = dure_app::ProviderRecoveryPolicyV1 {
            provider_id,
            accounts,
            groups,
            ..policy.clone()
        };
        let pool = observe_pool(
            state,
            &others,
            (policy, &source),
            None,
            observed_at_ms,
            record.source_interaction_profile() == AgentInteractionProfileV1::NativeCli,
            project_set,
        )
        .await?;
        // A login last read used up takes the Agent only once a new reading
        // shows room, however old the last is: without that, two providers at
        // their limits would pass the Agent to and fro.
        let used_up = state
            .store
            .provider_recovery_exhausted(&others.provider_id, None)
            .await
            .map_err(|_| "agent_recovery_store_failed")?;
        // None of this is the login's own fault, so it is left out of this look
        // alone: its person may take it out of a group again, or sign it in.
        set_aside.used_up.extend(pool.set_aside.unusable);
        set_aside.used_up.extend(pool.set_aside.other_organization);
        rooms.extend(pool.rooms);
        for account in others.accounts {
            // One that was signed in again under its name is a new login.
            if !used_up
                .iter()
                .any(|used| used.credential_generation == account.profile.credential_generation)
            {
                continue;
            }
            if has_set_aside(record, &account.profile)
                || set_aside.used_up.contains(&account.profile)
            {
                continue;
            }
            let login = account.execution_profile();
            if let Some(reset_ms) = state
                .credential_profiles
                .observe_profile_login(&others.provider_id, &login, observed_at_ms)
                .await
                .and_then(|reading| reading.opens_at_ms(observed_at_ms))
                && let Some(resume_at_ms) = dure_app_sqlite::resume_after_reset(
                    record.attempt_id(),
                    reset_ms,
                    record.failure_created_at_ms(),
                )
            {
                opens.push(other_reset::OtherResetV1 {
                    login: account.profile.clone(),
                    resume_at_ms,
                });
            }
            waits_on.push(account.profile.clone());
            set_aside.used_up.push(account.profile);
        }
    }
    Ok(GoOnLookV1 {
        set_aside,
        rooms,
        waits_on,
        opens,
    })
}

/// Selects again where no login failed.
async fn reselect(
    state: &ServiceState,
    record: &AgentRecoveryAttemptV1,
    set_aside: &AgentRecoverySetAsideV1,
    observed_at_ms: i64,
) -> Result<AgentRecoveryAttemptV1, &'static str> {
    let (project_set, effective_policy) =
        crate::project_accounts::effective_recovery_policy_for_agent(
            state,
            record.agent_id(),
            record.provider_id(),
            observed_at_ms,
        )
        .await
        .map_err(project_accounts_recovery_error)?;
    let last_turn_finished_at_ms = native_turn_finished_at(state, record).await?;
    state
        .store
        .reselect_agent_recovery_target_with_policy(dure_app_sqlite::AgentRecoveryReselectInputV1 {
            attempt_id: record.attempt_id(),
            set_aside,
            rooms: &[],
            failure_code: None,
            observed_at_ms,
            last_turn_finished_at_ms,
            policy_override: effective_policy.as_ref().map(|p| (p, &project_set)),
        })
        .await
        .map_err(|_| "agent_recovery_store_failed")
}

/// Whether a terminal Agent that may go on with another provider waits for text
/// that its person has typed there and not sent (#2857): any move would end
/// it. Once the limit has reset, the Agent's own provider goes on instead.
async fn waits_for_unsent_text(
    state: &ServiceState,
    record: &AgentRecoveryAttemptV1,
    now_ms: i64,
) -> Result<bool, &'static str> {
    let AgentRecoveryAttemptV1::Native(native) = record else {
        return Ok(false);
    };
    if record.target().is_none() || !may_go_on(&native.native_failure, now_ms) {
        return Ok(false);
    }
    Ok(matches!(
        stable_native(state, record.agent_id()).await?,
        Some((_, _, Ok(inspection)))
            if !inspection.is_exited_exact() && inspection.holds_unsent_text()
    ))
}

/// Whether the failure is a limit that lasts, of an Agent that may go on with
/// another provider.
fn may_go_on(failure: &AgentNativeTurnFailureV1, now_ms: i64) -> bool {
    let window = failure.go_on_window;
    window.is_some_and(|window| now_ms < window.limit_ends_at_ms)
}

/// When the limit that stopped a terminal Agent on `source` at
/// `stopped_at_ms` ended or will end, as `reading` of its login says.
async fn stopped_limit_end(
    state: &ServiceState,
    reading: &crate::provider_login_observation::ProviderLoginObservationV1,
    source: &AgentRuntimeSelectionV1,
    conversation: Option<&str>,
    stopped_at_ms: i64,
    now_ms: i64,
) -> Option<i64> {
    agent_runtime_transition_apply::native::waiting_limit(
        state,
        reading,
        source,
        conversation,
        now_ms,
    )
    .await
    .map(|limit| limit.resets_at_ms)
    .or_else(|| reading.stopped_limit_ends_at_ms(stopped_at_ms))
}

/// Whether the limit is over that a terminal's move to another provider is for:
/// by the end known when it stopped, or by a newer reading, since the reading
/// then may have been too old to say which window ran out.
async fn limit_is_over(
    state: &ServiceState,
    record: &AgentRecoveryAttemptV1,
    now_ms: i64,
) -> Result<bool, &'static str> {
    let AgentRecoveryAttemptV1::Native(native) = record else {
        return Ok(false);
    };
    let Some(window) = native.native_failure.go_on_window else {
        return Ok(false);
    };
    if record.other_provider().is_none() {
        return Ok(false);
    }
    if window.limit_ends_at_ms <= now_ms {
        return Ok(true);
    }
    let Some((source, authority, Ok(inspection))) = stable_native(state, record.agent_id()).await?
    else {
        return Ok(false);
    };
    let Some(reading) = state
        .credential_profiles
        .observe_profile_login(&source.provider_id, &source.execution_profile, now_ms)
        .await
    else {
        return Ok(false);
    };
    // One from before the stop says nothing new: a window that has reset since
    // may be another than the one that ran out.
    if reading
        .usage
        .captured_at_ms
        .is_none_or(|captured_at_ms| captured_at_ms <= window.stopped_at_ms)
    {
        return Ok(false);
    }
    let conversation =
        agent_runtime_transition_apply::native_source_conversation(&authority, &inspection);
    let ends_at_ms = stopped_limit_end(
        state,
        &reading,
        &source,
        conversation.as_deref(),
        window.stopped_at_ms,
        now_ms,
    )
    .await;
    Ok(ends_at_ms.is_some_and(|ends_at_ms| ends_at_ms <= now_ms))
}

/// Whether the stop that recovery took up as `attempt_id` still stands, for a
/// move that waits for its person's answer about the folder.
pub(crate) async fn move_still_wanted(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    attempt_id: &str,
    target: &dure_app::ProviderRecoveryAccountV1,
) -> Result<bool, &'static str> {
    let attempts = state
        .store
        .agent_recovery_attempts(agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    let Some(mut record) = attempts
        .into_iter()
        .last()
        .filter(|record| record.attempt_id() == attempt_id)
    else {
        return Ok(false);
    };
    let now_ms = now_ms().map_err(|_| "agent_recovery_clock_unavailable")?;
    let over = match &record {
        AgentRecoveryAttemptV1::Native(native) => {
            native.continuation != dure_app::AgentNativeRecoveryContinuationV1::NotStarted
                || native
                    .native_failure
                    .go_on_window
                    .is_some_and(|window| window.limit_ends_at_ms <= now_ms)
        }
        AgentRecoveryAttemptV1::Conversation(_) => record
            .resume_at_ms()
            .is_some_and(|resume_at_ms| resume_at_ms <= now_ms),
    };
    if over || record.stopped() == Some(&AgentRecoveryStopV1::Superseded) {
        return Ok(false);
    }
    // An earlier target's failed start leaves its journal and no source.
    let after_failed_target = matches!(
        read_locked(state, agent_id).await,
        Ok(AgentRuntimeObservedV1::Transitioning { transition, .. })
            if record.owns_runtime_operation(&transition.intent.operation_id)
    );
    // The attempt set that account aside: its person's permission and the
    // failure decide, not whether it waits for a reset instead. An Agent that
    // exited by itself isn't moved, as recovery itself wouldn't.
    *record.target_mut() = Some(target.clone());
    let may_start = may_start(state, &record, after_failed_target).await?;
    Ok(matches!(may_start, MayStartV1::Yes | MayStartV1::Undecided))
}

/// Why the attempt's Agent can't go on with the other provider it holds once
/// its terminal has no unsent text: Dure can't read its conversation.
async fn unread_conversation(
    state: &ServiceState,
    record: &AgentRecoveryAttemptV1,
) -> Result<Option<String>, &'static str> {
    let Some(target_provider) = record.other_provider() else {
        return Ok(None);
    };
    let Some((selection, authority, Ok(inspection))) =
        stable_native(state, record.agent_id()).await?
    else {
        return Ok(None);
    };
    let conversation =
        agent_runtime_transition_apply::native_source_conversation(&authority, &inspection);
    Ok(agent_runtime_transition_apply::conversation_refusal(
        state,
        &selection,
        target_provider,
        conversation.as_deref(),
    )
    .await)
}

/// Before a target's first apply, read what this host observes about the pool:
/// the app's latest usage feeds the usage owner, and logins known signed out,
/// out of the agent's model or shared with the source are set aside before the
/// owner selects again. Then the chosen login is asked whether it is signed
/// in, the way its launch would. When no login is left, the attempt waits for
/// the reported reset if the policy continues after one, or stops.
async fn check_target(
    state: &ServiceState,
    record: AgentRecoveryAttemptV1,
) -> Result<AgentRecoveryAttemptV1, &'static str> {
    let settings = state.other_resets.settings();
    let observed_at_ms = now_ms().map_err(|_| "agent_recovery_clock_unavailable")?;
    let (project_set, effective_policy) =
        crate::project_accounts::effective_recovery_policy_for_agent(
            state,
            record.agent_id(),
            record.provider_id(),
            observed_at_ms,
        )
        .await
        .map_err(project_accounts_recovery_error)?;
    let Some(policy) = (match effective_policy.clone() {
        Some(policy) => Some(policy),
        None if project_set.needs_check() => None,
        None => state
            .store
            .provider_recovery_policy(record.provider_id())
            .await
            .map_err(|_| "agent_recovery_store_failed")?,
    }) else {
        return Ok(record);
    };
    // The target goes on with the model its launch inherits.
    let model = target_model(state, record.agent_id()).await?;
    let mut pool = observe_pool(
        state,
        &policy,
        (&policy, &record.source_login()),
        model.as_deref(),
        observed_at_ms,
        record.source_interaction_profile() == AgentInteractionProfileV1::NativeCli,
        &project_set,
    )
    .await?;
    let last_turn_finished_at_ms = native_turn_finished_at(state, &record).await?;
    let mut record = state
        .store
        .reselect_agent_recovery_target_with_policy(dure_app_sqlite::AgentRecoveryReselectInputV1 {
            attempt_id: record.attempt_id(),
            set_aside: &pool.set_aside,
            rooms: &pool.rooms,
            failure_code: None,
            observed_at_ms,
            last_turn_finished_at_ms,
            policy_override: effective_policy.as_ref().map(|p| (p, &project_set)),
        })
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    let mut look = None;
    while record.stopped().is_none() {
        // Only an Agent left without an account of its own provider looks at
        // another provider's, also when it would wait for its own reset.
        if look.is_none()
            && (record.other_provider().is_some()
                || (record.resume_at_ms().is_some()
                    && record.goes_on_elsewhere(&policy, observed_at_ms)))
        {
            let selection = state
                .store
                .agent_runtime_selection(record.agent_id())
                .await
                .map_err(|_| "agent_recovery_store_failed")?;
            let found = observe_go_on_accounts(
                state,
                &policy,
                &record,
                selection.as_ref(),
                observed_at_ms,
                &project_set,
            )
            .await?;
            pool.rooms.extend(found.rooms);
            record = state
                .store
                .reselect_agent_recovery_target_with_policy(
                    dure_app_sqlite::AgentRecoveryReselectInputV1 {
                        attempt_id: record.attempt_id(),
                        set_aside: &found.set_aside,
                        rooms: &pool.rooms,
                        failure_code: None,
                        observed_at_ms,
                        last_turn_finished_at_ms,
                        policy_override: effective_policy.as_ref().map(|p| (p, &project_set)),
                    },
                )
                .await
                .map_err(|_| "agent_recovery_store_failed")?;
            look = Some((found.set_aside.used_up, found.waits_on, found.opens));
            continue;
        }
        let Some(target) = record.target() else {
            break;
        };
        if !state
            .credential_profiles
            .login_signed_out(
                &target.profile.provider_id,
                &target.execution_profile(),
                observed_at_ms,
            )
            .await
        {
            break;
        }
        let used_up = look.as_ref().map(|(used_up, ..)| used_up.as_slice());
        record = set_aside_target(
            state,
            &record,
            (used_up.unwrap_or_default(), &pool.rooms),
            "agent_recovery_target_signed_out",
        )
        .await?;
    }
    // One that stays on its account goes nowhere at another provider's reset.
    let stays = matches!(
        record.held(),
        Some(dure_app::AgentRecoveryHoldV1::Pinned | dure_app::AgentRecoveryHoldV1::Unlisted)
    );
    let used_up = look
        .filter(|_| !stays)
        .map(|(_, logins, opens)| other_reset::UsedUpV1 {
            logins: logins
                .into_iter()
                .filter(|login| !has_set_aside(&record, login))
                .collect(),
            opens,
        });
    state.other_resets.looked(
        &record,
        used_up.unwrap_or_default(),
        observed_at_ms,
        settings,
    );
    Ok(record)
}

/// Whether the attempt has set this login aside, which it never takes again.
fn has_set_aside(
    record: &AgentRecoveryAttemptV1,
    login: &dure_app::ProviderCredentialProfileV1,
) -> bool {
    let aside = [
        record.unusable_targets(),
        record.other_organization_targets(),
    ];
    aside.concat().iter().any(|aside| {
        aside.provider_id == login.provider_id && aside.is_login(&login.execution_profile())
    })
}

/// Sets the current target aside for this attempt and selects the next one.
/// Without a look at the pool, the accounts used up and the rooms of the rest,
/// the next pass's `check_target` ranks the rest again.
async fn set_aside_target(
    state: &ServiceState,
    record: &AgentRecoveryAttemptV1,
    (used_up, rooms): (
        &[dure_app::ProviderCredentialProfileV1],
        &[dure_app::ProviderAccountRoomV1],
    ),
    code: &str,
) -> Result<AgentRecoveryAttemptV1, &'static str> {
    let observed_at_ms = now_ms().map_err(|_| "agent_recovery_clock_unavailable")?;
    let (project_set, effective_policy) =
        crate::project_accounts::effective_recovery_policy_for_agent(
            state,
            record.agent_id(),
            record.provider_id(),
            observed_at_ms,
        )
        .await
        .map_err(project_accounts_recovery_error)?;
    let last_turn_finished_at_ms = native_turn_finished_at(state, record).await?;
    let set_aside = AgentRecoverySetAsideV1 {
        unusable: record
            .target()
            .map(|target| vec![target.profile.clone()])
            .unwrap_or_default(),
        used_up: used_up.to_vec(),
        ..AgentRecoverySetAsideV1::default()
    };
    state
        .store
        .reselect_agent_recovery_target_with_policy(dure_app_sqlite::AgentRecoveryReselectInputV1 {
            attempt_id: record.attempt_id(),
            set_aside: &set_aside,
            rooms,
            failure_code: Some(code),
            observed_at_ms,
            last_turn_finished_at_ms,
            policy_override: effective_policy.as_ref().map(|p| (p, &project_set)),
        })
        .await
        .map_err(|_| "agent_recovery_store_failed")
}

/// The code to stop with when a target that failed to start after the source
/// stopped failed on something every account would meet: the runtime, Hmux
/// or the source, such as a writer conflict, a stop refusal or a launch
/// fence. Recovery then stops and leaves every account usable. `None` when
/// the target's own login failed, which gives the next account a reason to
/// succeed.
fn failure_every_account_meets(transition: &AgentRuntimeTransitionRecordV1) -> Option<&str> {
    match &transition.target_failure {
        Some(failure) if failure.kind.is_login_failure() => None,
        Some(failure) => Some(&failure.provider_code),
        None => Some(REPAIR_REQUIRED),
    }
}

/// Whether a stop kept the source for the login the switch goes to, which
/// the provider says can't be used where the conversation runs (#2662).
fn kept_for_target_login(transition: &AgentRuntimeTransitionRecordV1) -> bool {
    transition.state == AgentRuntimeTransitionStateV1::SourceRetained
        && transition.retained_login == Some(dure_app::AgentRuntimeRetainedLoginV1::Target)
}

/// Whether a move to another provider kept its source for text typed in the
/// terminal just before the stop.
fn kept_for_text(transition: &AgentRuntimeTransitionRecordV1) -> bool {
    transition.state == AgentRuntimeTransitionStateV1::SourceRetained
        && transition.intent.moves_provider()
        && transition.retained_reason.as_deref() == Some(AgentBusyReason::InputPending.code())
}

/// Whether an apply refused before admission because the target's login
/// itself is unavailable or changed since it was chosen.
fn login_refused_before_admission(code: &str) -> bool {
    if code == crate::provider_credential_profile::FIRST_SETUP_OPEN {
        return true;
    }
    [
        ProviderCredentialProfileErrorV1::Unavailable,
        ProviderCredentialProfileErrorV1::StaleGeneration,
    ]
    .iter()
    .any(|error| error.code() == code)
}

/// Whether an attempt may switch the conversation's account or continue it
/// now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MayStartV1 {
    Yes,
    /// The provider exited and no queued input authorizes a start.
    OnNextStart,
    /// The failure is no longer current, or the policy no longer covers the
    /// attempt: a person, a new turn or another failure took over.
    Superseded,
    /// The failure's own terminal or Chat runs a turn, whose end decides, or
    /// its terminal shows a dialog, whose answer does.
    Undecided,
}

/// `after_failed_target` means an earlier target of this attempt failed to
/// start after it stopped the source, so the native Host failure that started
/// the attempt is already consumed and only the policy is checked again.
async fn may_start(
    state: &ServiceState,
    record: &AgentRecoveryAttemptV1,
    after_failed_target: bool,
) -> Result<MayStartV1, &'static str> {
    if !policy_allows(state, record).await? {
        return Ok(MayStartV1::Superseded);
    }
    let record = match record {
        AgentRecoveryAttemptV1::Native(_) if after_failed_target => return Ok(MayStartV1::Yes),
        AgentRecoveryAttemptV1::Native(record) => {
            // A Host that answers too late decides nothing: the attempt stays
            // unfinished and the next pass asks again. Any other answer that
            // is not this Host generation means the failure is not current.
            let Some((selection, authority, inspection)) =
                stable_native(state, &record.agent_id).await?
            else {
                return Ok(MayStartV1::Superseded);
            };
            let inspection = match inspection {
                Ok(inspection) => inspection,
                Err(
                    HmuxSessionInspectionFailure::DescriptorTimeout
                    | HmuxSessionInspectionFailure::DescriptorUnprobed,
                ) => return Err("agent_recovery_host_unavailable"),
                Err(_) => return Ok(MayStartV1::Superseded),
            };
            if selection.revision != record.source_selection_revision {
                return Ok(MayStartV1::Superseded);
            }
            let mut may_start =
                native_may_start(&inspection, &record.provider_id, &record.native_failure);
            if may_start == MayStartV1::Undecided
                && stands_at_claude_limit(
                    state,
                    &selection,
                    &authority,
                    &inspection,
                    &record.provider_id,
                    &record.native_failure,
                )
                .await
            {
                may_start = MayStartV1::Yes;
            }
            // Text typed at the limit holds a move back, or the wait for the
            // reset, and ends nothing.
            if may_start == MayStartV1::Superseded
                && record.native_failure.go_on_window.is_some()
                && inspection.terminal_epoch == record.native_failure.terminal_epoch
                && inspection.attention_id() == Some(record.native_failure.attention_id.as_str())
                && inspection.turn_failure_beside_text() == Some(record.native_failure.reason)
            {
                let goes_elsewhere = record
                    .target
                    .as_ref()
                    .is_some_and(|target| target.profile.provider_id != record.provider_id);
                return Ok(if goes_elsewhere {
                    MayStartV1::Yes
                } else {
                    MayStartV1::Undecided
                });
            }
            if may_start == MayStartV1::Superseded
                && record.target.is_none()
                && record.resume_at_ms.is_some()
                && rests_after_scheduled_turns(
                    state,
                    &selection,
                    &authority,
                    &inspection,
                    &record.native_failure,
                )
                .await
            {
                return Ok(MayStartV1::Yes);
            }
            return Ok(may_start);
        }
        AgentRecoveryAttemptV1::Conversation(record) => record,
    };
    let read = state
        .store
        .read_agent_timeline(&AgentTimelineReadRequestV1 {
            schema_version: 1,
            interaction_session_id: record.source.interaction_session_id.clone(),
            direction: AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: crate::agent_conversation_outcome::OUTCOME_TAIL_ROWS,
        })
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    let same_conversation = matches!(&read, AgentTimelineReadV1::Page { page }
        if page.binding.interaction_session_id == record.source.interaction_session_id
            && page.binding.agent_id == record.source.agent_id
            && page.binding.provider_id == record.source.provider_id
            && page.binding.execution_profile == record.source.execution_profile
            && page.binding.timeline_epoch == record.source.timeline_epoch
            && page.binding.provider_conversation_ref == record.source.provider_conversation_ref
            && page.goal.as_ref().map(|goal| goal.revision) == record.goal_revision);
    let AgentTimelineReadV1::Page { page } = &read else {
        return Ok(MayStartV1::Superseded);
    };
    if !same_conversation {
        return Ok(MayStartV1::Superseded);
    }
    let resting = page.active_turn.is_none() && page.pending_requests.is_empty();
    let failed_as_held = page
        .latest_failure
        .as_ref()
        .is_some_and(|failure| failure.is_still(&record.failure));
    if !resting || !failed_as_held {
        // A turn Claude began by itself ends the wait only once it has ended
        // and its records don't say that the conversation scheduled it.
        if !state
            .store
            .agent_recovery_wait_unwritten(&record.attempt_id)
            .await
            .map_err(|_| "agent_recovery_store_failed")?
        {
            return Ok(MayStartV1::Superseded);
        }
        // Without its provider that turn never ends, and an attempt that held
        // it would keep the conversation from being relaunched.
        if !resting
            && state
                .agent_conversation_runtimes
                .resolve(&page.binding)
                .is_ok()
        {
            return Ok(MayStartV1::Undecided);
        }
        if !resting
            || crate::agent_conversation_outcome::ConversationOutcome::from_page(page)
                .provider_exit
                .is_some()
            || !chat_ran_only_scheduled_turns(state, record).await?
        {
            return Ok(MayStartV1::Superseded);
        }
    }
    // A saved failed turn is not queued work. In particular, the old
    // conversation may outlive the process its owner replaced elsewhere.
    // An unavailable runtime alone proves no exit: wait for its observation
    // or attachment instead of launching another process on that inference.
    if !after_failed_target
        && !state
            .store
            .has_queued_agent_turns(&record.source.interaction_session_id)
            .await
            .map_err(|_| "agent_recovery_store_failed")?
    {
        if crate::agent_conversation_outcome::ConversationOutcome::from_page(page)
            .provider_exit
            .is_some()
        {
            return Ok(MayStartV1::OnNextStart);
        }
        if state
            .agent_conversation_runtimes
            .resolve(&page.binding)
            .is_err()
        {
            return Err("agent_recovery_host_unavailable");
        }
    }
    Ok(MayStartV1::Yes)
}

/// What a native terminal's Host says of the failure an attempt recorded.
/// The exact failure still shown lets the attempt go on. A turn running in
/// the same terminal decides nothing yet: Claude Code at a limit takes each
/// cron prompt up and drops it, which reads as a turn until its Host shows
/// the same stop again (#2466). So the turn's end decides: that stop lets the
/// attempt go on, while a finished turn or another failure supersedes it, as
/// does anything shown in another terminal. Nor does a dialog the Host waits
/// on there: the confirmation of a sign-in stands over the failure, which is
/// shown again once the person answers it. A wait for the reset also outlives
/// finished turns the conversation scheduled (`rests_after_scheduled_turns`).
fn native_may_start(
    inspection: &HmuxSessionInspection,
    provider_id: &ProviderIdV1,
    failure: &AgentNativeTurnFailureV1,
) -> MayStartV1 {
    if shows_failure(inspection, provider_id, failure) {
        MayStartV1::Yes
    } else if inspection.terminal_epoch == failure.terminal_epoch
        && (inspection.host_input_reason()
            == Some(hmux_session_protocol::AgentInputReason::TerminalDialog)
            || (inspection.is_agent_working() && !inspection.is_agent_at_rest()))
    {
        // Work a turn left in the background holds the attempt too.
        MayStartV1::Undecided
    } else {
        MayStartV1::Superseded
    }
}

/// Whether Claude still stands at the limit an attempt moves it from
/// (#2662), where the Host can't say so: in the failure's terminal it waits
/// on another dialog, or reads the turn as working once the dialog was
/// closed, Claude's limit message is still the conversation's latest word,
/// and the login's reading still keeps the conversation's model waiting, as
/// the switch's admission reads it. A person's prompt, or a turn, since ends
/// the message.
async fn stands_at_claude_limit(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    inspection: &HmuxSessionInspection,
    provider_id: &ProviderIdV1,
    failure: &AgentNativeTurnFailureV1,
) -> bool {
    if !moves_from_claude_limit(provider_id, failure)
        || inspection.terminal_epoch != failure.terminal_epoch
        || (inspection.terminal_dialog().is_none() && inspection.working_turn().is_none())
    {
        return false;
    }
    let Some(conversation) =
        agent_runtime_transition_apply::native_source_conversation(authority, inspection)
    else {
        return false;
    };
    agent_runtime_transition_apply::limit_message(state, selection, &conversation)
        .await
        .is_some()
        && agent_runtime_transition_apply::native::login_reading_keeps_waiting(
            state,
            selection,
            Some(&conversation),
        )
        .await
}

/// Whether the failure's own terminal rests, with nothing asked and nothing
/// typed, after turns that only prompts the conversation scheduled started. A
/// cron job that fires between the reset and the continuation runs a real turn
/// (#2487), which neither resumes the interrupted task nor says that a person
/// took over. The Host shows such a turn as it does a person's, so the
/// provider's own records tell them apart.
async fn rests_after_scheduled_turns(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    inspection: &HmuxSessionInspection,
    failure: &AgentNativeTurnFailureV1,
) -> bool {
    if inspection.terminal_epoch != failure.terminal_epoch
        || !inspection.is_agent_at_rest()
        || inspection.controller_input_pending != Some(false)
    {
        return false;
    }
    let (Some(conversation), Ok(since)) = (
        agent_runtime_transition_apply::native_source_conversation(authority, inspection),
        u64::try_from(failure.observed_at_ms),
    ) else {
        return false;
    };
    only_scheduled_turns_since(state, selection, &conversation, since, true).await
}

/// `rests_after_scheduled_turns` for a Chat, whose timeline shows a turn that
/// Claude began by itself without what began it: a prompt the conversation
/// scheduled, or a background task that reported back. After a report Claude
/// may have gone on with the failed turn, which a Chat would send again whole.
async fn chat_ran_only_scheduled_turns(
    state: &ServiceState,
    record: &AgentRecoveryRecordV1,
) -> Result<bool, &'static str> {
    let (Some(conversation), Ok(since)) = (
        record.source.provider_conversation_ref.as_deref(),
        u64::try_from(record.failure.created_at_ms),
    ) else {
        return Ok(false);
    };
    let Some(selection) = state
        .store
        .agent_runtime_selection(&record.source.agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?
    else {
        return Ok(false);
    };
    Ok(only_scheduled_turns_since(state, &selection, conversation, since, false).await)
}

/// The reset a same-account continuation waits for, while it is still ahead.
fn reset_ahead(record: &AgentRecoveryAttemptV1, observed_at_ms: i64) -> Option<i64> {
    record
        .resume_at_ms()
        .filter(|resume_at_ms| record.target().is_none() && observed_at_ms < *resume_at_ms)
}

/// Whether this failure still owns automatic continuation, and until when it
/// waits. Human queue admission retains priority in the caller, including
/// when recovery stops.
pub(crate) async fn advance(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<AgentRecoveryHoldV1, &'static str> {
    if !state.is_mutation_authority() {
        return Ok(AgentRecoveryHoldV1::Released);
    }
    // Recovery and manual runtime changes use the same per-Agent order.
    let _agent_guard = state.agent_operations.acquire(agent_id).await;
    // What a person chose for this Agent's rest goes before what recovery
    // would do by itself (#3902). Recovery then reads the runtime it left.
    crate::agent_runtime_transition_apply::try_at_rest_locked(
        state,
        agent_id,
        crate::agent_runtime_transition_apply::Look::AtRest,
    )
    .await;
    let before = state
        .store
        .latest_agent_recovery(agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    let resumes_attempt = owns_unfinished_attempt(state, agent_id).await?;
    let mut result = advance_locked(state, agent_id, resumes_attempt).await;
    // A pass that ends the attempt it resumed, because something newer
    // superseded it, leaves the Agent to that. A newer failure, such as one of
    // a turn Claude ran on its own (#2790), needs an attempt of its own, and
    // nothing wakes the Agent again for it.
    if resumes_attempt
        && matches!(result, Ok(AgentRecoveryHoldV1::Released))
        && !owns_unfinished_attempt(state, agent_id).await?
    {
        result = advance_locked(state, agent_id, false).await;
    }
    if !result.is_ok_and(AgentRecoveryHoldV1::owns) {
        state.native_recovery_watches.settle(agent_id);
        Box::pin(crate::folder_questions::moves::look_again(state, agent_id)).await;
    }
    if !matches!(result, Ok(AgentRecoveryHoldV1::WaitsUntil(_))) {
        state.native_limits.release_text(agent_id);
    }
    let after = state
        .store
        .latest_agent_recovery(agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    if before != after {
        state
            .agent_conversations
            .publish_recovery_change(agent_id)
            .await
            .map_err(|error| error.code())?;
    }
    result
}

async fn advance_locked(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    resumes_attempt: bool,
) -> Result<AgentRecoveryHoldV1, &'static str> {
    let observed_at_ms = now_ms().map_err(|_| "agent_recovery_clock_unavailable")?;
    let (native, last_turn_finished_at_ms, passes, reached, policy_revision) =
        match observe_native_failure(state, agent_id, observed_at_ms).await? {
            NativeObservationV1::Failure {
                failure,
                last_turn_finished_at_ms,
                passes,
                reached,
                policy_revision,
            } => (
                Some(*failure),
                last_turn_finished_at_ms,
                passes,
                reached,
                policy_revision,
            ),
            NativeObservationV1::Nothing => (None, None, false, None, None),
            // The Host pass reports each episode once, so this looks again. An
            // unfinished attempt is reported in every pass.
            NativeObservationV1::Unanswered => {
                if !resumes_attempt {
                    return Ok(AgentRecoveryHoldV1::WaitsUntil(
                        observed_at_ms + HOST_RECHECK_MS,
                    ));
                }
                (None, None, false, None, None)
            }
            // Nothing new decides the Agent's episode: unless an earlier attempt
            // still owns work, there is nothing to write.
            NativeObservationV1::Unchanged => {
                if !resumes_attempt {
                    return Ok(AgentRecoveryHoldV1::Released);
                }
                (None, None, false, None, None)
            }
        };
    // Only a failure that could prepare work or an existing attempt needs
    // the journal. Never consume the failure while its source is being moved.
    if (native.is_some() || resumes_attempt)
        && let AgentRuntimeObservedV1::Stable { authority, .. } = read_locked(state, agent_id)
            .await
            .map_err(|_| "agent_recovery_store_failed")?
        && let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = *authority
        && let Some(crate::managed_rehost_recovery::PendingNativeRehost::Applying { .. }) =
            crate::managed_rehost_recovery::pending_native_rehost(state, &authority).await
    {
        state.rehost_watches.wait(&authority);
        return Ok(AgentRecoveryHoldV1::Owned);
    }
    let observed = match &native {
        Some(failure) => Some(AgentFailureObservationV1::Native(
            AgentNativeFailureObservationV1 {
                failure,
                last_turn_finished_at_ms,
                passes,
            },
        )),
        None if resumes_attempt => None,
        None => match observe_chat_quota(state, agent_id, observed_at_ms).await? {
            ChatQuotaV1::Nothing => None,
            ChatQuotaV1::Unread => {
                return Ok(AgentRecoveryHoldV1::WaitsUntil(
                    observed_at_ms + QUOTA_READING_LOOK_MS,
                ));
            }
            ChatQuotaV1::ResetsAt(resets_at_ms) => {
                Some(AgentFailureObservationV1::QuotaReset(resets_at_ms))
            }
        },
    };
    let (project_set, effective_policy) = if let Some(selection) = state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?
    {
        crate::project_accounts::effective_recovery_policy_for_agent(
            state,
            agent_id,
            &selection.provider_id,
            observed_at_ms,
        )
        .await
        .map_err(project_accounts_recovery_error)?
    } else {
        Default::default()
    };
    let prepared = state
        .store
        .prepare_agent_recovery_with_policy(
            agent_id,
            observed_at_ms,
            observed,
            effective_policy.as_ref().map(|p| (p, &project_set)),
        )
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    let dure_app_sqlite::RecoveryPreparation::Ready(prepared) = prepared else {
        return Ok(AgentRecoveryHoldV1::Owned);
    };
    let Some(record) = prepared else {
        if let (Some(failure), Some(reached)) = (&native, reached.as_ref()) {
            state.native_limits.decide(
                agent_id,
                &failure.terminal_epoch,
                &failure.attention_id,
                LimitDecisionV1::Reached {
                    models: reached.models.clone(),
                    resets_at_ms: reached.resets_at_ms,
                    refresh: ReachedRefreshV1::OnChange {
                        read_at_ms: reached.read_at_ms,
                        policy_revision,
                    },
                },
                reached.stamp.clone(),
            );
        }
        return Ok(AgentRecoveryHoldV1::Released);
    };
    let matches_observed = matches!(
        (&record, &native),
        (AgentRecoveryAttemptV1::Native(attempt), Some(failure))
            if attempt.native_failure.terminal_epoch == failure.terminal_epoch
                && attempt.native_failure.attention_id == failure.attention_id
    );
    // Boxed: the attempt's future is large, and its callers' are too.
    let result = Box::pin(advance_attempt(state, agent_id, observed_at_ms, record)).await;
    if let (Some(failure), Some(reached)) = (&native, reached.as_ref()) {
        reconcile_reached_limit(state, agent_id, failure, reached, matches_observed, &result).await;
    }
    result
}

async fn advance_attempt(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    observed_at_ms: i64,
    mut record: AgentRecoveryAttemptV1,
) -> Result<AgentRecoveryHoldV1, &'static str> {
    let mut read_again = false;
    // Each pass returns, sets one more login aside, counts one more move kept
    // for text or reads the accounts once, so the pool and that count's limit
    // bound it.
    let operation_id = loop {
        if record.stopped().is_some() {
            return stopped_result(record.stopped());
        }
        if record.other_provider().is_none() {
            state.native_limits.release_text(agent_id);
        }
        let operation_id = record
            .runtime_operation_id()
            .map_err(|_| "agent_recovery_identity_invalid")?;
        let current = read_locked(state, agent_id)
            .await
            .map_err(|_| "agent_recovery_store_failed")?;
        // Owned and not this try's journal: an earlier target's failed one.
        let after_failed_target = matches!(current, AgentRuntimeObservedV1::Transitioning { .. });
        let owns_runtime = match current {
            AgentRuntimeObservedV1::Stable { selection, .. } => {
                // A pick the Chat took from its next turn kept the runtime a
                // wait for the reset holds (#2718). A terminal's selection
                // never changes in place.
                let selection = if record.target().is_none()
                    && matches!(record, AgentRecoveryAttemptV1::Conversation(_))
                {
                    state
                        .store
                        .agent_runtime_selection_before_in_place(
                            &selection,
                            record.source_selection_revision(),
                        )
                        .await
                        .map_err(|_| "agent_recovery_store_failed")?
                } else {
                    *selection
                };
                (selection.revision == record.source_selection_revision()
                    && selection.interaction_profile == record.source_interaction_profile()
                    && &selection.execution_profile == record.source_execution_profile())
                    || selection.selected_by_operation_id.as_ref() == Some(&operation_id)
            }
            // A target that failed to start leaves its journal for the next.
            AgentRuntimeObservedV1::Transitioning { transition, .. } => {
                record.owns_runtime_operation(&transition.intent.operation_id)
            }
            AgentRuntimeObservedV1::Closed { .. } | AgentRuntimeObservedV1::Unmanaged => false,
        };
        if !owns_runtime {
            return stop(state, &record, AgentRecoveryStopV1::Superseded).await;
        }
        let transition = state
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .map_err(|_| "agent_recovery_store_failed")?;
        // The deferred journal owns only the next explicit start. Even if
        // this process stopped before settling its attempt, recovery must
        // never wake it or resend the old failure, now or after that start.
        // A stop that kept the source left no target to start: it fails
        // below, as its first pass does.
        if transition.as_ref().is_some_and(|transition| {
            transition.deferred_target.is_some()
                && transition.state != AgentRuntimeTransitionStateV1::SourceRetained
        }) {
            return stop(state, &record, AgentRecoveryStopV1::Superseded).await;
        }
        if transition.is_none() && other_provider_withdrawn(state, &record).await? {
            let set_aside = AgentRecoverySetAsideV1::default();
            record = reselect(state, &record, &set_aside, observed_at_ms).await?;
            continue;
        }
        // Its own provider can take the turn again, so the move is off.
        if transition.is_none() && Box::pin(limit_is_over(state, &record, observed_at_ms)).await? {
            let set_aside = AgentRecoverySetAsideV1 {
                limit_over: true,
                ..AgentRecoverySetAsideV1::default()
            };
            record = reselect(state, &record, &set_aside, observed_at_ms).await?;
            continue;
        }
        let mut on_next_start = false;
        match transition.as_ref().map(|transition| transition.state) {
            Some(AgentRuntimeTransitionStateV1::RepairRequired) => {
                if let Some(code) = transition.as_ref().and_then(failure_every_account_meets) {
                    return stop(
                        state,
                        &record,
                        AgentRecoveryStopV1::Failed { code: code.into() },
                    )
                    .await;
                }
                record = set_aside_target(state, &record, (&[], &[]), REPAIR_REQUIRED).await?;
                continue;
            }
            // The stop kept the source, read again after its journal was
            // written but before this attempt stopped: why, from the journal,
            // as the first pass acts on the stop's refusal (#2662).
            Some(AgentRuntimeTransitionStateV1::SourceRetained) => {
                let code = transition
                    .as_ref()
                    .and_then(|transition| transition.retained_reason.clone())
                    .filter(|reason| KeptCause::of(reason).is_none())
                    .unwrap_or_else(|| {
                        crate::agent_runtime_stop_boundary::SOURCE_RETAINED_CODE.to_owned()
                    });
                if transition.as_ref().is_some_and(kept_for_target_login) {
                    record = set_aside_target(state, &record, (&[], &[]), &code).await?;
                    continue;
                }
                // Text typed just before the stop: the move waits for it as it
                // does for text it finds before it begins.
                if transition.as_ref().is_some_and(kept_for_text)
                    && matches!(&record, AgentRecoveryAttemptV1::Native(native)
                        if native.kept_for_text < MAX_KEPT_FOR_TEXT)
                {
                    let kept = AgentRecoverySetAsideV1 {
                        kept_for_text: true,
                        ..AgentRecoverySetAsideV1::default()
                    };
                    record = reselect(state, &record, &kept, observed_at_ms).await?;
                    continue;
                }
                return stop(state, &record, AgentRecoveryStopV1::Failed { code }).await;
            }
            Some(AgentRuntimeTransitionStateV1::Superseded) => {
                return stop(state, &record, AgentRecoveryStopV1::Superseded).await;
            }
            None => match may_start(state, &record, after_failed_target).await? {
                MayStartV1::Superseded => {
                    return stop(state, &record, AgentRecoveryStopV1::Superseded).await;
                }
                // Nothing switches or types under a running turn or an open
                // dialog: the attempt keeps what it holds until that ends.
                MayStartV1::Undecided => {
                    return Ok(reset_ahead(&record, observed_at_ms)
                        .map(|own_ms| state.other_resets.wakes_at(&record, own_ms, observed_at_ms))
                        .map_or(AgentRecoveryHoldV1::Owned, AgentRecoveryHoldV1::WaitsUntil));
                }
                // A same-account continuation after a reset has no target to
                // check, until another provider's reset comes first.
                MayStartV1::Yes
                    if record.resume_at_ms().is_some()
                        && !state.other_resets.due(&record, observed_at_ms) => {}
                // With every login set aside before any apply, the store may
                // have turned the switch into a wait for the reported reset.
                allowed @ (MayStartV1::Yes | MayStartV1::OnNextStart) => {
                    // The accounts are looked at before the first wait for
                    // unsent text, so it names only a move that can follow,
                    // and again once the text is gone.
                    let waited = state.native_limits.held_for_text().contains(agent_id);
                    let waits = Ok(AgentRecoveryHoldV1::WaitsUntil(
                        observed_at_ms + HOST_RECHECK_MS,
                    ));
                    if waited && waits_for_unsent_text(state, &record, observed_at_ms).await? {
                        return waits;
                    }
                    on_next_start = allowed == MayStartV1::OnNextStart;
                    // That takes a while, in which a person may have gone on.
                    if !read_again
                        && let Some(provider) =
                            state.other_resets.reads_again(&record, observed_at_ms)
                    {
                        crate::account_usage::read_again(state, &provider).await;
                        read_again = true;
                        continue;
                    }
                    record = check_target(state, record).await?;
                    if record.stopped().is_some() {
                        continue;
                    }
                    if waits_for_unsent_text(state, &record, observed_at_ms).await? {
                        let unread = Box::pin(unread_conversation(state, &record));
                        if let Some(code) = unread.await? {
                            record = set_aside_target(state, &record, (&[], &[]), &code).await?;
                            continue;
                        }
                        if record.other_provider().is_some() {
                            state.native_limits.hold_for_text(agent_id);
                        }
                        return waits;
                    }
                }
            },
            _ => {}
        }
        // A move to another provider hands over a turn to go on with, which
        // an Agent that ended without one doesn't start.
        if on_next_start && (record.target().is_none() || record.other_provider().is_some()) {
            return stop(state, &record, AgentRecoveryStopV1::Superseded).await;
        }
        if let (None, Some(_)) = (record.target(), record.resume_at_ms()) {
            // The same runtime continues; only the provider's reset is awaited.
            if let Some(own_ms) = reset_ahead(&record, observed_at_ms) {
                return Ok(AgentRecoveryHoldV1::WaitsUntil(
                    state.other_resets.wakes_at(&record, own_ms, observed_at_ms),
                ));
            }
            if record.repairs_passing_fault() {
                let answered = passing_fault::reaches_provider(state, &record).await;
                let (epoch, episode) = match &record {
                    AgentRecoveryAttemptV1::Conversation(record) => (
                        record.source.timeline_epoch.as_str(),
                        record.failure.item_id.as_str(),
                    ),
                    AgentRecoveryAttemptV1::Native(record) => (
                        record.native_failure.terminal_epoch.as_str(),
                        record.native_failure.attention_id.as_str(),
                    ),
                };
                state
                    .native_limits
                    .note_fault(agent_id, epoch, episode, |fault| {
                        fault.unreached = !answered;
                    });
                if !answered {
                    return Ok(AgentRecoveryHoldV1::WaitsUntil(
                        observed_at_ms + passing_fault::UNREACHED_RECHECK_MS,
                    ));
                }
            }
            break operation_id;
        }
        if let Some(committed) = transition
            .filter(|transition| transition.state == AgentRuntimeTransitionStateV1::Committed)
        {
            // This process may have ended between the move and its handover.
            if record.other_provider().is_some() {
                agent_runtime_transition_apply::tell_moved_target(state, &committed).await;
            }
            break operation_id;
        }
        let Some(target) = record.target() else {
            return Err("agent_recovery_accounts_exhausted");
        };
        // The conversation stays in the runtime mode it failed in. Preserve
        // stops a native source only at its exact settled failure.
        let mut body = switch_body(
            agent_id,
            record.source_interaction_profile(),
            record.source_selection_revision(),
            target.execution_profile(),
        );
        body.target_provider_id = record.other_provider().cloned();
        // Keep the large transition future off the recovery caller's stack.
        let applied = Box::pin(agent_runtime_transition_apply::apply_recovery_locked(
            state,
            &record.runtime_attempt_id(),
            body,
            on_next_start,
        ))
        .await;
        if on_next_start
            && applied
                .as_ref()
                .is_err_and(|error| error.code == "agent_runtime_target_deferred")
        {
            return stop(state, &record, AgentRecoveryStopV1::Superseded).await;
        }
        // The target check may have chosen another target since this pass
        // began, and with it another operation.
        let operation_id = record
            .runtime_operation_id()
            .map_err(|_| "agent_recovery_identity_invalid")?;
        let Err(error) = applied else {
            break operation_id;
        };
        let transition = state
            .store
            .agent_runtime_transition(&operation_id)
            .await
            .map_err(|_| "agent_recovery_store_failed")?;
        let target_kept = transition.as_ref().is_some_and(kept_for_target_login);
        if transition.as_ref().is_some_and(kept_for_text) {
            // The next pass waits for that text, as its journal says.
            continue;
        }
        match transition.map(|transition| transition.state) {
            // The target failed after the source stopped: the next pass
            // reads why from its journal, as a replay does.
            Some(AgentRuntimeTransitionStateV1::RepairRequired) => continue,
            None if login_refused_before_admission(&error.code) => {
                record = set_aside_target(state, &record, (&[], &[]), &error.code).await?;
                continue;
            }
            // Another provider that can't take the agent, for whatever
            // reason, leaves it where it would have been without that
            // provider: the next one, or the wait for the reset.
            None if record.other_provider().is_some() => {
                // Unsent text is no fault of the account's.
                if waits_for_unsent_text(state, &record, observed_at_ms).await? {
                    return Ok(AgentRecoveryHoldV1::WaitsUntil(
                        observed_at_ms + HOST_RECHECK_MS,
                    ));
                }
                record = set_aside_target(state, &record, (&[], &[]), &error.code).await?;
                continue;
            }
            // The login it switches to kept the source, so another account
            // may still take the conversation (#2662).
            Some(AgentRuntimeTransitionStateV1::SourceRetained) if target_kept => {
                let code = crate::agent_runtime_stop_boundary::retained_reason(&error)
                    .unwrap_or(&error.code)
                    .to_owned();
                record = set_aside_target(state, &record, (&[], &[]), &code).await?;
                continue;
            }
            // Any other refusal, such as the source's, is not the
            // account's fault either.
            _ => {
                let code = crate::agent_runtime_stop_boundary::retained_reason(&error)
                    .unwrap_or(&error.code)
                    .to_owned();
                return stop(state, &record, AgentRecoveryStopV1::Failed { code }).await;
            }
        }
    };
    // The handover the move gave the other provider goes on with the turn.
    if record.other_provider().is_some() {
        return stop(state, &record, AgentRecoveryStopV1::Superseded).await;
    }
    let record = match record {
        AgentRecoveryAttemptV1::Native(native) => {
            return Box::pin(continue_native(state, &native, &operation_id)).await;
        }
        AgentRecoveryAttemptV1::Conversation(record) => record,
    };
    let turn_policy = crate::project_accounts::effective_recovery_policy_for_agent(
        state,
        &record.source.agent_id,
        &record.source.provider_id,
        observed_at_ms,
    )
    .await
    .map_err(project_accounts_recovery_error)?
    .1;
    match state
        .agent_conversations
        .start_recovery_turn(&record, turn_policy.as_ref())
        .await
    {
        Ok(Some(receipt)) if receipt.state != AgentTurnEffectStateV1::Failed => {
            Ok(AgentRecoveryHoldV1::Owned)
        }
        Ok(Some(_)) => Err("agent_recovery_turn_unconfirmed"),
        // Verification can have deferred the turn without stopping this
        // attempt. Keep its goal until the next pass, even if the check
        // just finished. A person's queued input still goes first.
        Ok(None) if owns_unfinished_attempt(state, agent_id).await? => {
            Ok(AgentRecoveryHoldV1::Owned)
        }
        Ok(None) => Ok(AgentRecoveryHoldV1::Released),
        // Runtime recovery relaunches the conversation and publishes its
        // readiness; this turn waits for it.
        Err(AgentConversationApiErrorV1::RuntimeUnavailable) => {
            crate::agent_runtime_recovery::request_stable(state, &record.source.agent_id).await;
            Ok(AgentRecoveryHoldV1::Owned)
        }
        Err(error) => {
            stop(
                state,
                &AgentRecoveryAttemptV1::Conversation(record),
                AgentRecoveryStopV1::Failed {
                    code: error.code().into(),
                },
            )
            .await?;
            Err(error.code())
        }
    }
}

/// The stable native terminal runtime of an Agent and its exact Host
/// observation, or `None` when the Agent is not one. Each caller decides
/// what a Host that cannot answer means for it.
pub(crate) async fn stable_native(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<
    Option<(
        AgentRuntimeSelectionV1,
        AgentCheckpointBindingAuthorityV1,
        Result<HmuxSessionInspection, HmuxSessionInspectionFailure>,
    )>,
    &'static str,
> {
    let AgentRuntimeObservedV1::Stable {
        selection,
        authority,
    } = read_locked(state, agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?
    else {
        return Ok(None);
    };
    let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = *authority else {
        return Ok(None);
    };
    if selection.interaction_profile != AgentInteractionProfileV1::NativeCli {
        return Ok(None);
    }
    let inspection = query_hmux_for_runtime_transition(
        &state.hmux_identity,
        &authority.binding.session_id,
        &authority.runtime_workspace_id,
        &authority_stop_fence(&authority),
    )
    .await
    .and_then(|inspection| {
        if inspection.provider_id == selection.provider_id.as_str() {
            Ok(inspection)
        } else {
            Err(HmuxSessionInspectionFailure::DescriptorMismatch)
        }
    });
    Ok(Some((*selection, authority, inspection)))
}

/// The model by which the logins the Agent may move to are judged.
async fn target_model(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Option<String>, &'static str> {
    let selection = state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    Ok(match selection {
        Some(selection) => agent_runtime_transition_apply::successor_model(state, &selection).await,
        None => None,
    })
}

/// When the conversation of a native attempt's terminal last finished a turn;
/// see `AgentNativeFailureObservationV1`. Read as an account is selected again,
/// since the pass that does so may have seen no failure when it began.
async fn native_turn_finished_at(
    state: &ServiceState,
    record: &AgentRecoveryAttemptV1,
) -> Result<Option<i64>, &'static str> {
    if !matches!(record, AgentRecoveryAttemptV1::Native(_)) {
        return Ok(None);
    }
    let Some((selection, authority, inspection)) = stable_native(state, record.agent_id()).await?
    else {
        return Ok(None);
    };
    let conversation = match &inspection {
        Ok(inspection) => {
            agent_runtime_transition_apply::native_source_conversation(&authority, inspection)
        }
        Err(_) => authority.binding.provider_conversation_id.clone(),
    };
    Ok(match conversation {
        Some(conversation) => last_turn_finished_at(state, &selection, &conversation).await,
        None => None,
    })
}

/// What the owner observes of a native terminal Agent's Host now.
enum NativeObservationV1 {
    /// No failure the owner acts on.
    Nothing,
    /// The Host answered too late, as on a busy computer.
    Unanswered,
    /// The episode a usage reading decided stands as no newer reading of the
    /// account changes it: the Host was not looked at.
    Unchanged,
    /// A failure another account, the reset or a short wait can continue.
    /// `reached` is set when a usage reading decided an untyped limit (a
    /// group's limit or Claude's limit dialog), so it can still be listed if
    /// recovery does not continue the agent.
    Failure {
        failure: Box<AgentNativeTurnFailureV1>,
        /// See `AgentNativeFailureObservationV1`.
        last_turn_finished_at_ms: Option<i64>,
        /// See `AgentNativeFailureObservationV1`.
        passes: bool,
        reached: Option<ReachedLimitReadV1>,
        policy_revision: Option<u64>,
    },
}

/// The reading that decided an untyped limit (a group's limit or Claude's
/// limit dialog).
#[derive(Clone)]
struct ReachedLimitReadV1 {
    models: Option<String>,
    resets_at_ms: i64,
    read_at_ms: i64,
    stamp: Option<crate::provider_login_observation::UsageCheckStampV1>,
}

/// Whether the provider reports its quotas per group of models, so an error
/// its Host gives no reason for may be a group's limit (#1925).
fn reads_quota_groups(provider_id: &ProviderIdV1) -> bool {
    dure_app::quota_group_providers_v1().any(|provider| provider == provider_id.as_str())
}

/// Whether one of the Agent's attempts still owns work, read without a
/// write: unstopped, before its turn is admitted or its prompt delivered.
pub(crate) async fn owns_unfinished_attempt(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<bool, &'static str> {
    Ok(state
        .store
        .agent_recovery_attempts(agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?
        .iter()
        .any(|attempt| match attempt {
            AgentRecoveryAttemptV1::Conversation(record) => {
                record.stopped.is_none() && record.continuation.is_none()
            }
            AgentRecoveryAttemptV1::Native(record) => {
                record.stopped.is_none()
                    && !matches!(
                        record.continuation,
                        AgentNativeRecoveryContinuationV1::Delivered { .. }
                    )
            }
        }))
}

/// The settled failure another account can continue that a native terminal
/// Agent's Host shows now, when its provider has recovery on: a limit, or a
/// sign-in that expired. Only the Host's typed facts count; terminal output
/// never does. An error the Host gives no reason for, from a provider that
/// reports its quotas per group of models, counts as a limit when the
/// account's latest usage reading finds the agent's group used up with a
/// reset ahead; with recovery off, that limit is only noted for display. A
/// provider error that passes by itself counts whatever the policy.
async fn observe_native_failure(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    observed_at_ms: i64,
) -> Result<NativeObservationV1, &'static str> {
    let Some(selection) = state
        .store
        .agent_runtime_selection(agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?
        .filter(|selection| selection.interaction_profile == AgentInteractionProfileV1::NativeCli)
    else {
        return Ok(NativeObservationV1::Nothing);
    };
    let policy = state
        .store
        .provider_recovery_policy(&selection.provider_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?
        .filter(|policy| {
            policy.active_at(observed_at_ms)
                || policy.goes_on_at(AgentInteractionProfileV1::NativeCli, observed_at_ms)
        });
    let reads_quota_groups = reads_quota_groups(&selection.provider_id);
    // Claude shows its limit in a dialog no hook reports (#2662, #4592). Read
    // it with recovery off too so `agent_recovery.waits` reports the limit
    // while recovery does not continue it. A fault that passes needs no
    // policy either (#4529).
    let reads_limit_dialog = writes_api_errors(selection.provider_id.as_str());
    let repairs_faults = dure_app::repairs_terminal_faults(selection.provider_id.as_str());
    if policy.is_none() && !reads_quota_groups && !reads_limit_dialog && !repairs_faults {
        return Ok(NativeObservationV1::Nothing);
    }
    let policy_revision = policy.as_ref().map(|policy| policy.revision);
    let reads_usage = reads_quota_groups || reads_limit_dialog;
    // The stamp is taken before the reading, so a reading written in between
    // reads as newer at the next pass.
    let (stamp, reading) = if reads_usage {
        (
            state
                .credential_profiles
                .usage_check_stamp(&selection.provider_id),
            state
                .credential_profiles
                .observe_profile_login(
                    &selection.provider_id,
                    &selection.execution_profile,
                    observed_at_ms,
                )
                .await,
        )
    } else {
        (None, None)
    };
    // An episode a reading decided for good, or on the account's latest
    // reading and current policy, needs no look at its Host: the pass
    // forgets the decision as soon as it sees the episode end.
    if reads_usage
        && state.native_limits.unchanged(
            agent_id,
            reading
                .as_ref()
                .and_then(|reading| reading.usage.captured_at_ms),
            policy_revision,
            stamp.clone(),
        )
    {
        return Ok(NativeObservationV1::Unchanged);
    }
    let Some((source, authority, inspection)) = stable_native(state, agent_id).await? else {
        return Ok(NativeObservationV1::Nothing);
    };
    let inspection = match inspection {
        Ok(inspection) => inspection,
        Err(
            HmuxSessionInspectionFailure::DescriptorTimeout
            | HmuxSessionInspectionFailure::DescriptorUnprobed,
        ) => return Ok(NativeObservationV1::Unanswered),
        Err(_) => return Ok(NativeObservationV1::Nothing),
    };
    // The episode is the Host's attention, or, once Claude's dialog was
    // closed, the dialog's: the Host reads the turn it stood over as
    // working with none.
    let after_dialog = inspection
        .working_turn()
        .filter(|_| reads_limit_dialog && inspection.attention_id().is_none())
        .and_then(|turn| {
            state
                .native_limits
                .dialog_of(agent_id, &inspection.terminal_epoch, turn)
        });
    let Some(attention_id) = inspection.attention_id().or(after_dialog.as_deref()) else {
        return Ok(NativeObservationV1::Nothing);
    };
    // With both switches off, only a limit the Agent stopped at since its
    // person let terminals go on with another provider is recovery's (#2857).
    let allowed_since_stop = inspection
        .attention_since_unix_ms()
        .and_then(|since| i64::try_from(since).ok())
        .filter(|since| {
            policy.as_ref().is_some_and(|policy| {
                policy.goes_on_at(AgentInteractionProfileV1::NativeCli, *since)
            })
        });
    // Such a limit is taken up beside unsent text too, which holds its move.
    let settled = inspection.settled_turn_failure().or_else(|| {
        inspection.turn_failure_beside_text().filter(|reason| {
            allowed_since_stop.is_some()
                && reason.account_recovery_cause() == Some(AccountRecoveryCauseV1::Limit)
        })
    });
    let (reason, reached, group, at_dialog) = match settled {
        Some(AgentTurnFailureReasonV1::ProviderError) if repairs_faults => {
            return Ok(passing_fault::observe(
                state,
                &source,
                &authority,
                &inspection,
                attention_id,
                observed_at_ms,
            )
            .await);
        }
        Some(reason) => (reason, None, false, false),
        None if reads_quota_groups && inspection.settled_untyped_error() => {
            let conversation =
                agent_runtime_transition_apply::native_source_conversation(&authority, &inspection);
            let model = agent_runtime_transition_apply::running_model(
                state,
                &source,
                conversation.as_deref(),
            )
            .await;
            match group_limit(reading.as_ref(), model.as_deref(), observed_at_ms) {
                Ok(used_up) => (
                    AgentTurnFailureReasonV1::UsageLimit,
                    Some(ReachedLimitReadV1 {
                        models: shown_limit_scope(used_up.group),
                        resets_at_ms: used_up.resets_at_ms,
                        read_at_ms: used_up.captured_at_ms,
                        stamp,
                    }),
                    true,
                    false,
                ),
                Err(decision) => {
                    // The next scheduled reading may be minutes away.
                    if matches!(decision, LimitDecisionV1::Undecided { .. })
                        && state.native_limits.is_new(
                            agent_id,
                            &inspection.terminal_epoch,
                            attention_id,
                        )
                    {
                        state
                            .account_usage
                            .check_after_error(selection.provider_id.as_str());
                    }
                    state.native_limits.decide(
                        agent_id,
                        &inspection.terminal_epoch,
                        attention_id,
                        decision,
                        stamp,
                    );
                    return Ok(NativeObservationV1::Nothing);
                }
            }
        }
        None if reads_limit_dialog
            && (inspection.terminal_dialog() == Some(attention_id) || after_dialog.is_some()) =>
        {
            let unread_since = state.native_limits.unread_since(
                agent_id,
                &inspection.terminal_epoch,
                attention_id,
            );
            let read = limit_dialog(
                state,
                &source,
                &authority,
                &inspection,
                reading.as_ref(),
                observed_at_ms,
                unread_since,
            )
            .await;
            let (limit, read_at_ms) = match read {
                Ok(found) => found,
                Err(decision) => {
                    state.native_limits.decide(
                        agent_id,
                        &inspection.terminal_epoch,
                        attention_id,
                        decision,
                        stamp,
                    );
                    return Ok(NativeObservationV1::Nothing);
                }
            };
            (
                AgentTurnFailureReasonV1::UsageLimit,
                Some(ReachedLimitReadV1 {
                    resets_at_ms: limit.resets_at_ms,
                    models: limit.models(),
                    read_at_ms,
                    stamp,
                }),
                false,
                true,
            )
        }
        None => return Ok(NativeObservationV1::Nothing),
    };
    // An agent still at its first sign-in has no conversation to move, so a
    // person's sign-in is its only way on: an attempt would only fail (#4102).
    if reason.account_recovery_cause() == Some(AccountRecoveryCauseV1::SignedOut)
        && agent_runtime_transition_apply::native_source_conversation(&authority, &inspection)
            .is_none()
    {
        return Ok(NativeObservationV1::Nothing);
    }
    let stopped_at_ms = allowed_since_stop
        .filter(|_| reason.account_recovery_cause() == Some(AccountRecoveryCauseV1::Limit));
    let Some(policy) =
        policy.filter(|policy| stopped_at_ms.is_some() || policy.active_at(observed_at_ms))
    else {
        // Recovery is off: nothing continues the agent, so its limit is
        // shown until it resets, or a newer reading says otherwise.
        if let Some(reached) = reached {
            state.native_limits.decide(
                agent_id,
                &inspection.terminal_epoch,
                attention_id,
                LimitDecisionV1::Reached {
                    models: reached.models,
                    resets_at_ms: reached.resets_at_ms,
                    refresh: ReachedRefreshV1::OnChange {
                        read_at_ms: reached.read_at_ms,
                        policy_revision,
                    },
                },
                reached.stamp,
            );
        }
        return Ok(NativeObservationV1::Nothing);
    };
    // Only a continuation after a limit's reset needs the completed turns
    // and the login's reset, which the Host does not report but the
    // login's recorded limit windows do; other observations keep their
    // stored shape. A signed-out login has no reset to wait for. A group's
    // limit always keeps the reset that made it one.
    // Claude's limit dialog holds its terminal's keys, so nothing is typed
    // there, nor into the turn it stood over: with no account to move to,
    // the person answers it.
    let continues_after_reset = !at_dialog
        && policy.continue_after_reset
        && reason.account_recovery_cause() == Some(AccountRecoveryCauseV1::Limit);
    let turn_completed_count = continues_after_reset
        .then(|| inspection.turn_completed_count())
        .flatten();
    let conversation = (continues_after_reset || stopped_at_ms.is_some())
        .then(|| {
            agent_runtime_transition_apply::native_source_conversation(&authority, &inspection)
        })
        .flatten();
    let last_turn_finished_at_ms = match &conversation {
        Some(conversation) if continues_after_reset => {
            last_turn_finished_at(state, &source, conversation).await
        }
        _ => None,
    };
    let limit_resets_at_ms = match (&reached, &reading) {
        (Some(used_up), _) if group => Some(used_up.resets_at_ms),
        (_, Some(reading)) if continues_after_reset && !reading.usage.model_weekly.is_empty() => {
            agent_runtime_transition_apply::native::waiting_limit(
                state,
                reading,
                &source,
                conversation.as_deref(),
                observed_at_ms,
            )
            .await
            .map(|limit| limit.resets_at_ms)
            .or_else(|| reading.limit_resets_at_ms())
        }
        _ if continues_after_reset => {
            state
                .credential_profiles
                .observe_limit_reset(
                    &selection.provider_id,
                    &selection.execution_profile,
                    observed_at_ms,
                )
                .await
        }
        _ => None,
    };
    // No move to another provider starts once the limit is over.
    let go_on_window = match stopped_at_ms {
        Some(stopped_at_ms) => Some(AgentGoOnWindowV1 {
            stopped_at_ms,
            limit_ends_at_ms: match (&reached, &reading) {
                (Some(reached), _) => Some(reached.resets_at_ms),
                (None, Some(reading)) => {
                    stopped_limit_end(
                        state,
                        reading,
                        &source,
                        conversation.as_deref(),
                        stopped_at_ms,
                        observed_at_ms,
                    )
                    .await
                }
                (None, None) => None,
            }
            // Later than that, nothing says that the limit still stands.
            .unwrap_or(stopped_at_ms + crate::provider_login_observation::FIVE_HOURS_MS),
        }),
        None => None,
    };
    let source_credential_generation = state
        .credential_profiles
        .generation_at_start(
            &selection.provider_id,
            &selection.execution_profile,
            inspection.created_unix_ms(),
        )
        .await;
    // The record keeps the shape a typed limit writes, so a backend that
    // predates group limits reads it: the gates tell its error apart by the
    // provider (`shows_failure`).
    Ok(NativeObservationV1::Failure {
        failure: Box::new(AgentNativeTurnFailureV1 {
            terminal_epoch: inspection.terminal_epoch.clone(),
            attention_id: attention_id.to_owned(),
            reason,
            observed_at_ms,
            turn_completed_count,
            limit_resets_at_ms,
            source_credential_generation,
            go_on_window,
        }),
        last_turn_finished_at_ms,
        passes: false,
        reached,
        policy_revision: Some(policy.revision),
    })
}

/// The longest that recovery holds a Chat turn stopped at a quota for a usage
/// reading that decides it: a night, since the app reads every 15 min but not
/// while the computer sleeps.
const QUOTA_READING_WAIT_MS: i64 = 12 * 60 * 60 * 1_000;
/// How often it looks meanwhile.
const QUOTA_READING_LOOK_MS: i64 = 60 * 1_000;
/// How long after the stop a reading that still shows room may lag behind it.
const QUOTA_READING_LAG_MS: i64 = 15 * 60 * 1_000;

/// What the account's usage reading says of the quota a Chat turn stopped at.
enum ChatQuotaV1 {
    /// No such turn waits for a decision, or no reading will decide it.
    Nothing,
    /// No reading shows the quota used up yet; a newer one may.
    Unread,
    ResetsAt(i64),
}

/// When the quota that stopped a Chat Agent's last turn resets. A provider
/// that limits each group of its models (agy, #1925) ends such a turn without
/// its reset, and the latest reading may be from before the group ran out: an
/// attempt made then would find nothing to wait for and stop. A reading taken
/// well after the stop that shows room says that the quota has reset.
async fn observe_chat_quota(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    observed_at_ms: i64,
) -> Result<ChatQuotaV1, &'static str> {
    let Some(binding) = state
        .store
        .agent_interaction_for_agent(agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?
        .filter(|binding| reads_quota_groups(&binding.provider_id))
    else {
        return Ok(ChatQuotaV1::Nothing);
    };
    let AgentRuntimeObservedV1::Stable { selection, .. } = read_locked(state, agent_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?
    else {
        return Ok(ChatQuotaV1::Nothing);
    };
    // The person's own agy login is never read (`read_login_usage`).
    if selection.interaction_profile != AgentInteractionProfileV1::StructuredProtocol
        || selection.execution_profile == AgentExecutionProfileV1::ProviderDefault
    {
        return Ok(ChatQuotaV1::Nothing);
    }
    let policy = state
        .store
        .provider_recovery_policy(&binding.provider_id)
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    let page = crate::agent_conversation_outcome::read_tail(
        &state.store,
        &binding,
        crate::agent_conversation_outcome::OUTCOME_TAIL_ROWS,
    )
    .await
    .map_err(|_| "agent_recovery_store_failed")?;
    let (Some(policy), Some(page)) = (policy, page) else {
        return Ok(ChatQuotaV1::Nothing);
    };
    // Recovery starts no Chat whose process ended (`MayStartV1::OnNextStart`).
    if crate::agent_conversation_outcome::ConversationOutcome::from_page(&page)
        .provider_exit
        .is_some()
    {
        return Ok(ChatQuotaV1::Nothing);
    }
    let Some(failure) = page.latest_failure.filter(|failure| {
        failure.reason == AgentTurnFailureReasonV1::UsageLimit
            && policy.permits(
                AgentInteractionProfileV1::StructuredProtocol,
                failure.created_at_ms,
                None,
                true,
            )
            // A change that replaced the runtime since took the turn over.
            && (selection.selected_by_operation_id.is_none()
                || failure.created_at_ms >= selection.updated_at_ms)
            && page
                .recovery
                .as_ref()
                .is_none_or(|attempt| attempt.failure_item_id != failure.item_id)
    }) else {
        return Ok(ChatQuotaV1::Nothing);
    };
    if state
        .store
        .waited_for_a_reset(&binding, &failure)
        .await
        .map_err(|_| "agent_recovery_store_failed")?
    {
        return Ok(ChatQuotaV1::Nothing);
    }
    let reading = state
        .credential_profiles
        .observe_profile_login(
            &binding.provider_id,
            &selection.execution_profile,
            observed_at_ms,
        )
        .await;
    let model = selection.model.as_ref().map(|model| model.as_str());
    let waited_ms = observed_at_ms.saturating_sub(failure.created_at_ms);
    let has_room_since = reading
        .as_ref()
        .filter(|reading| reading.group_has_room(model))
        .and_then(|reading| reading.usage.captured_at_ms)
        .filter(|read_at_ms| *read_at_ms >= failure.created_at_ms + QUOTA_READING_LAG_MS);
    Ok(match group_limit(reading.as_ref(), model, observed_at_ms) {
        Ok(used_up) => ChatQuotaV1::ResetsAt(used_up.resets_at_ms),
        Err(LimitDecisionV1::Undecided { .. }) => match has_room_since {
            Some(read_at_ms) => ChatQuotaV1::ResetsAt(read_at_ms),
            None if waited_ms < QUOTA_READING_WAIT_MS => ChatQuotaV1::Unread,
            None => ChatQuotaV1::Nothing,
        },
        Err(_) => ChatQuotaV1::Nothing,
    })
}

/// Whether recovery holds the Chat Agent's stopped turn for a usage reading
/// that says when its quota resets. No attempt records that yet, also not
/// between that reading and recovery's next look.
pub(crate) async fn awaits_quota_reading(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    observed_at_ms: i64,
) -> Result<bool, &'static str> {
    observe_chat_quota(state, agent_id, observed_at_ms)
        .await
        .map(|quota| !matches!(quota, ChatQuotaV1::Nothing))
}

/// Whether recovery is going to continue the Agent's stopped turn: it has an
/// unfinished attempt, or waits for the reading that starts one.
pub(crate) async fn holds_turn(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<bool, &'static str> {
    let now = now_ms().map_err(|_| "agent_recovery_clock_unavailable")?;
    Ok(owns_unfinished_attempt(state, agent_id).await?
        || awaits_quota_reading(state, agent_id, now).await?)
}

/// How long after its first look recovery still looks for the message Claude
/// writes of a limit or an error its Host already shows.
const LIMIT_MESSAGE_WAIT_MS: i64 = 10_000;

/// What a look decides that found no such message, the first one at
/// `unread_since`: nothing yet, until it was looked for long enough.
fn unread(unread_since: Option<i64>, observed_at_ms: i64) -> LimitDecisionV1 {
    let first_looked_at_ms = unread_since.unwrap_or(observed_at_ms);
    if observed_at_ms.saturating_sub(first_looked_at_ms) >= LIMIT_MESSAGE_WAIT_MS {
        LimitDecisionV1::NeverALimit
    } else {
        LimitDecisionV1::Unread { first_looked_at_ms }
    }
}

/// Whether the dialog Claude shows, which the Host knows only as a dialog,
/// or the turn it stood over, is its limit's (#2662): Claude's limit
/// message is the conversation's
/// latest word since its latest turn, and the account's latest reading says
/// a window that keeps the model it runs waiting is used up, as the switch
/// that moves it reads it. Claude writes its message apart from the dialog,
/// so a look that finds none, or cannot read the records, decides nothing
/// yet: only a look at least [`LIMIT_MESSAGE_WAIT_MS`] after the first one
/// (`unread_since`) that still finds none makes the dialog never a limit. One
/// the reading does not find used up waits for a newer reading.
async fn limit_dialog(
    state: &ServiceState,
    source: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
    inspection: &HmuxSessionInspection,
    reading: Option<&crate::provider_login_observation::ProviderLoginObservationV1>,
    observed_at_ms: i64,
    unread_since: Option<i64>,
) -> Result<(crate::provider_login_observation::LaunchLimit, i64), LimitDecisionV1> {
    let unread = unread(unread_since, observed_at_ms);
    let conversation =
        agent_runtime_transition_apply::native_source_conversation(authority, inspection)
            .ok_or_else(|| unread.clone())?;
    agent_runtime_transition_apply::limit_message(state, source, &conversation)
        .await
        .ok_or(unread)?;
    let reading = reading.ok_or(LimitDecisionV1::Undecided { read_at_ms: None })?;
    if let Some(limit) = agent_runtime_transition_apply::native::waiting_limit(
        state,
        reading,
        source,
        Some(&conversation),
        observed_at_ms,
    )
    .await
    {
        let read_at_ms = reading.usage.captured_at_ms.unwrap_or(observed_at_ms);
        Ok((limit, read_at_ms))
    } else {
        Err(LimitDecisionV1::Undecided {
            read_at_ms: reading.usage.captured_at_ms,
        })
    }
}

/// What the account's latest usage reading says of an error with no reason
/// (#1925): the agent's group used up, with when it runs again, or else how
/// the episode stays decided. A reading taken before the error counts while
/// its reset is ahead. Only a model with no family word is never a limit;
/// a group with room, or one the reading does not name, waits for a newer
/// reading.
fn group_limit(
    reading: Option<&crate::provider_login_observation::ProviderLoginObservationV1>,
    model: Option<&str>,
    observed_at_ms: i64,
) -> Result<crate::provider_login_observation::UsedUpGroupV1, LimitDecisionV1> {
    if model.and_then(dure_app::quota_family_word).is_none() {
        return Err(LimitDecisionV1::NeverALimit);
    }
    let Some(reading) = reading else {
        return Err(LimitDecisionV1::Undecided { read_at_ms: None });
    };
    reading
        .used_up_group(model, observed_at_ms)
        .ok_or(LimitDecisionV1::Undecided {
            read_at_ms: reading.usage.captured_at_ms,
        })
}

/// Reconciles the display fact for an untyped limit (a group's limit or
/// Claude's limit dialog) after an attempt ran: if recovery stopped on this
/// episode without continuing it and the source terminal is still stable at
/// `failure.terminal_epoch` (never after `RepairRequired` stopped the source
/// or after a move), keep the limit in `limitsReached` until the episode
/// ends; otherwise forget it so recovery's own wait or move owns the episode.
async fn reconcile_reached_limit(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    failure: &AgentNativeTurnFailureV1,
    reached: &ReachedLimitReadV1,
    matches_observed: bool,
    result: &Result<AgentRecoveryHoldV1, &'static str>,
) {
    let stopped_on_source = matches_observed
        && matches!(
            result,
            Err("agent_recovery_accounts_exhausted" | "agent_recovery_failed")
        )
        && matches!(
            read_locked(state, agent_id).await,
            Ok(AgentRuntimeObservedV1::Stable { authority, .. })
                if matches!(
                    authority.as_ref(),
                    AgentRuntimeBindingAuthorityV1::NativeCli { authority }
                        if authority.terminal_epoch == failure.terminal_epoch
                )
        );
    if stopped_on_source {
        state.native_limits.decide(
            agent_id,
            &failure.terminal_epoch,
            &failure.attention_id,
            LimitDecisionV1::Reached {
                models: reached.models.clone(),
                resets_at_ms: reached.resets_at_ms,
                refresh: ReachedRefreshV1::UntilEpisodeEnds,
            },
            reached.stamp.clone(),
        );
    } else {
        state.native_limits.forget(agent_id);
    }
}

/// Whether the Host still shows the exact failure an attempt recorded: the
/// same episode, settled on the same typed reason. A provider that reports
/// its quotas per group of models settles a group's limit on an error with
/// no reason, which a usage reading made a usage limit, so for its usage
/// limit the same episode's error with no reason counts too. So does the
/// same episode's dialog for a limit recovery read from Claude's dialog.
fn shows_failure(
    inspection: &HmuxSessionInspection,
    provider_id: &ProviderIdV1,
    failure: &AgentNativeTurnFailureV1,
) -> bool {
    inspection.terminal_epoch == failure.terminal_epoch
        && inspection.attention_id() == Some(failure.attention_id.as_str())
        && (inspection.settled_turn_failure() == Some(failure.reason)
            || settles_group_limit(inspection, provider_id, failure)
            || shows_limit_dialog(inspection, provider_id, failure))
}

/// The Host waits on the dialog Claude shows at its limit (#2662), for a
/// usage limit with no reset to wait for: a dialog holds the terminal's
/// keys, so recovery only moves such an agent, and never types there.
fn shows_limit_dialog(
    inspection: &HmuxSessionInspection,
    provider_id: &ProviderIdV1,
    failure: &AgentNativeTurnFailureV1,
) -> bool {
    moves_from_claude_limit(provider_id, failure) && inspection.terminal_dialog().is_some()
}

/// An attempt that moves Claude from the limit its limit message names,
/// with no reset to wait for.
fn moves_from_claude_limit(provider_id: &ProviderIdV1, failure: &AgentNativeTurnFailureV1) -> bool {
    failure.reason == AgentTurnFailureReasonV1::UsageLimit
        && failure.limit_resets_at_ms.is_none()
        && writes_api_errors(provider_id.as_str())
}

/// The Host shows the error with no reason a group's limit ends a turn on,
/// for a usage limit of a provider that reports quotas per group of models.
fn settles_group_limit(
    inspection: &HmuxSessionInspection,
    provider_id: &ProviderIdV1,
    failure: &AgentNativeTurnFailureV1,
) -> bool {
    failure.reason == AgentTurnFailureReasonV1::UsageLimit
        && reads_quota_groups(provider_id)
        && inspection.settled_untyped_error()
}

/// Sends the conversation its one continuation prompt: on the runtime the
/// committed account switch selected once it is idle, or after the reset on
/// the unchanged source while it still shows the recorded failure, which
/// ended its turn, or rests after turns the conversation scheduled. The
/// prompt is claimed before it is written: a refusal that proves nothing was
/// written releases it for the next wake, and a prompt that may have been
/// written is never written again.
async fn continue_native(
    state: &ServiceState,
    record: &AgentNativeRecoveryRecordV1,
    operation_id: &OperationIdV1,
) -> Result<AgentRecoveryHoldV1, &'static str> {
    let attempt = AgentRecoveryAttemptV1::Native(Box::new(record.clone()));
    match &record.continuation {
        AgentNativeRecoveryContinuationV1::Delivered { .. } => {
            return Ok(AgentRecoveryHoldV1::Released);
        }
        // A claim found on replay may already have reached the terminal.
        AgentNativeRecoveryContinuationV1::Claimed { .. } => {
            return stop(
                state,
                &attempt,
                AgentRecoveryStopV1::Failed {
                    code: "agent_recovery_continuation_uncertain".into(),
                },
            )
            .await;
        }
        AgentNativeRecoveryContinuationV1::NotStarted => {}
    }
    let after_reset = record.target.is_none() && record.resume_at_ms.is_some();
    let committed_transition = if after_reset {
        None
    } else {
        let Some(transition) = state
            .store
            .agent_runtime_transition(operation_id)
            .await
            .map_err(|_| "agent_recovery_store_failed")?
            .filter(|transition| transition.state == AgentRuntimeTransitionStateV1::Committed)
        else {
            // The runtime journal still owns the switch; wake again later.
            return Ok(AgentRecoveryHoldV1::Owned);
        };
        Some(transition)
    };
    let committed_at_ms = committed_transition
        .as_ref()
        .map(|transition| transition.updated_at_ms);
    // The switch's runtime is the next revision, selected by this attempt;
    // a continuation after the reset stays on the source revision.
    let owns = |selection: &AgentRuntimeSelectionV1| {
        if after_reset {
            selection.revision == record.source_selection_revision
        } else {
            selection.selected_by_operation_id.as_ref() == Some(operation_id)
                && Some(selection.revision) == record.source_selection_revision.checked_add(1)
        }
    };
    let Some((selection, authority, inspection)) = stable_native(state, &record.agent_id)
        .await?
        .filter(|(selection, _, _)| owns(selection))
    else {
        return stop(state, &attempt, AgentRecoveryStopV1::Superseded).await;
    };
    if !policy_allows(state, &attempt).await? {
        return stop(state, &attempt, AgentRecoveryStopV1::Superseded).await;
    }
    // A Host that cannot answer says nothing; the selection above decided
    // whether recovery still owns the Agent.
    let inspection = inspection.ok();
    let conversation = inspection.as_ref().and_then(|inspection| {
        crate::agent_runtime_transition_apply::native_source_conversation(&authority, inspection)
    });
    if let Some(committed_at_ms) = committed_at_ms {
        let now = now_ms().map_err(|_| "agent_recovery_clock_unavailable")?;
        let watches = &state.native_recovery_watches;
        let epoch = authority.terminal_epoch.as_str();
        let facts = inspection
            .as_ref()
            .map(|inspection| TargetFacts::of(inspection, conversation.is_some()));
        match target_wait::next_step(
            facts,
            watches.engaged_after_turns(&record.agent_id, epoch),
            now.saturating_sub(committed_at_ms) > NATIVE_TARGET_READY_TIMEOUT_MS,
        ) {
            TargetStep::Deliver => {}
            TargetStep::Starting => return Ok(AgentRecoveryHoldV1::Owned),
            TargetStep::UntilChange => {
                watches.wait(&record.agent_id, epoch, inspection.as_ref().zip(facts));
                return Ok(AgentRecoveryHoldV1::Owned);
            }
            TargetStep::Stop(reason) => return stop(state, &attempt, reason).await,
        }
    } else {
        let failure = &record.native_failure;
        let stands = match &inspection {
            Some(inspection) => {
                shows_failure(inspection, &record.provider_id, failure)
                    || rests_after_scheduled_turns(
                        state, &selection, &authority, inspection, failure,
                    )
                    .await
            }
            None => false,
        };
        if !stands {
            // The source answered `may_start` in this pass, so after a reset
            // the next wake decides again.
            return Ok(AgentRecoveryHoldV1::Owned);
        }
    }
    let Some(provider_conversation_id) = conversation else {
        return Ok(AgentRecoveryHoldV1::Owned);
    };
    // Claude Code drops a pending wakeup as it resumes the conversation on
    // the account it moved to, and any workflows in flight were cut off; the
    // old account's records name both (#2662, #4645).
    let (gap, wakeup, workflows) = if record.target.is_some() && !after_reset {
        let source = AgentRuntimeSelectionV1 {
            execution_profile: record.source_execution_profile.clone(),
            ..selection.clone()
        };
        let gap = match committed_transition.as_ref() {
            Some(transition) => RestartGap::of(state, transition).await,
            None => None,
        };
        let as_of = u64::try_from(record.native_failure.observed_at_ms).unwrap_or_default();
        let cut_off_from = gap.map_or(record.native_failure.observed_at_ms, |gap| {
            gap.from_unix_ms.min(record.native_failure.observed_at_ms)
        });
        let started_at = committed_at_ms.unwrap_or(record.native_failure.observed_at_ms);
        let wakeup = dropped_wakeup(
            state,
            &source,
            Some(&selection),
            &provider_conversation_id,
            as_of,
        )
        .await;
        let workflows = cut_off_workflows(
            state,
            &source,
            Some(&selection),
            &provider_conversation_id,
            u64::try_from(cut_off_from).unwrap_or_default(),
            u64::try_from(started_at).unwrap_or_default(),
        )
        .await;
        (gap, wakeup, workflows)
    } else {
        (None, None, Vec::new())
    };
    let left_work = match &committed_transition {
        Some(transition) if record.target.is_some() => {
            left_work::look_again(state, transition).await.text()
        }
        _ => String::new(),
    };
    let session =
        WorkflowSessionGenerationV1::from_checkpoint_authority(&authority, &selection.provider_id);
    let after_limit_reset = after_reset
        && !attempt.repairs_passing_fault()
        && record.native_failure.reason.account_recovery_cause()
            == Some(AccountRecoveryCauseV1::Limit);
    if after_limit_reset
        && let Some(inspection) = inspection
            .as_ref()
            .filter(|inspection| inspection.limit_menu_open())
    {
        let now = now_ms().map_err(|_| "agent_recovery_clock_unavailable")?;
        if crate::limit_menu::status_for_agent(
            state,
            &record.agent_id,
            &selection,
            inspection,
            record.native_failure.limit_resets_at_ms,
            now,
        )
        .await
            != crate::limit_menu::LimitMenuResetReading::Reset
        {
            return Ok(AgentRecoveryHoldV1::Owned);
        }
        match state
            .workflow_prompt_deliverer
            .dismiss_limit_menu(session.clone())
            .await
        {
            Ok(dure_app::WorkflowLimitMenuDismissOutcomeV1::Closed) => {}
            _ => return Ok(AgentRecoveryHoldV1::Owned),
        }
    }
    let delivery_idempotency_key = format!("recovery:{}", record.attempt_id);
    let claimed = state
        .store
        .claim_native_agent_recovery_continuation(&record.attempt_id, &delivery_idempotency_key)
        .await
        .map_err(|_| "agent_recovery_store_failed")?;
    if claimed.continuation
        != (AgentNativeRecoveryContinuationV1::Claimed {
            delivery_idempotency_key: delivery_idempotency_key.clone(),
        })
    {
        return Ok(AgentRecoveryHoldV1::Released);
    }
    let request = WorkflowPromptDeliveryRequestV1 {
        runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux")
            .map_err(|_| "agent_recovery_identity_invalid")?,
        delivery_idempotency_key,
        session,
        intent: WorkflowPromptDeliveryIntentV1::ExistingConversation {
            provider_conversation_id,
        },
        handoff: match &record.target {
            Some(target) if !after_reset => {
                let now = now_ms().map_err(|_| "agent_recovery_clock_unavailable")?;
                let moved = AccountMoveV1 {
                    from: moved_account(
                        state,
                        &record.provider_id,
                        &record.source_execution_profile,
                        now,
                    )
                    .await?,
                    to: moved_account(state, &record.provider_id, &target.execution_profile(), now)
                        .await?,
                };
                let addons = session_continuation_addons(
                    gap,
                    &workflows,
                    wakeup.as_ref(),
                    u64::try_from(now).unwrap_or_default(),
                );
                let shared = state
                    .store
                    .shares_parent_account(&record.agent_id, &target.profile)
                    .await;
                native_continuation(attempt.cause(), &moved, &addons, shared) + &left_work
            }
            _ if attempt.repairs_passing_fault() => dure_app::CONTINUE_AFTER_FAULT_V1.to_owned(),
            _ => NATIVE_RESET_CONTINUATION.to_owned(),
        },
        start_wait: None,
    };
    match state.workflow_prompt_deliverer.deliver(request).await {
        Ok(evidence) => {
            if attempt.repairs_passing_fault() {
                let failure = &record.native_failure;
                state.native_limits.note_fault(
                    &record.agent_id,
                    &failure.terminal_epoch,
                    &failure.attention_id,
                    |fault| fault.went_on_at_ms = now_ms().ok(),
                );
            }
            state
                .store
                .settle_native_agent_recovery_continuation(&record.attempt_id, Some(&evidence))
                .await
                .map_err(|_| "agent_recovery_store_failed")?;
            Ok(AgentRecoveryHoldV1::Owned)
        }
        Err(failure) if !failure.may_have_written => {
            state
                .store
                .settle_native_agent_recovery_continuation(&record.attempt_id, None)
                .await
                .map_err(|_| "agent_recovery_store_failed")?;
            Ok(AgentRecoveryHoldV1::Owned)
        }
        Err(failure) => {
            stop(
                state,
                &attempt,
                AgentRecoveryStopV1::Failed { code: failure.code },
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_agent_sharing_its_leads_login_hears_why_once() {
        let moved = AccountMoveV1 {
            from: MovedAccountV1 {
                name: "full".into(),
                organization: None,
            },
            to: MovedAccountV1 {
                name: "shared".into(),
                organization: None,
            },
        };
        let cause = Some(AccountRecoveryCauseV1::Limit);
        let plain = native_continuation(cause, &moved, "", false);
        let shared = native_continuation(cause, &moved, "", true);
        assert!(!plain.contains("lead"));
        assert_eq!(
            shared,
            format!(
                "{plain} Dure used the lead’s account because no other eligible account was known to have room."
            )
        );
    }

    /// Recovery's move continues the turn with the restart gap, cut-off
    /// workflows, and the wakeup Claude Code dropped on resume, once, and adds
    /// nothing when none was present (#2662, #4645).
    #[test]
    fn a_moved_conversation_is_told_the_gap_workflows_and_wakeup_it_dropped() {
        let account = |name: &str| MovedAccountV1 {
            name: name.into(),
            organization: None,
        };
        let moved = AccountMoveV1 {
            from: account("work"),
            to: account("spare"),
        };
        let cause = Some(AccountRecoveryCauseV1::SignedOut);
        let plain = native_continuation(cause, &moved, "", false);
        assert!(plain.ends_with(ACCOUNT_MOVE_ENDED), "{plain}");
        let gap = Some(RestartGap {
            from_unix_ms: 0,
            to_unix_ms: 11_000,
        });
        let workflows = [dure_provider_profile::background_work::CutOffWorkflow {
            id: "wf_abc-123".into(),
            label: Some("review-all".into()),
        }];
        let wakeup = dure_provider_profile::background_work::PendingWakeup {
            prompt: "check the deploy".into(),
            reason: None,
            due_unix_ms: 600_000,
        };
        let addons = session_continuation_addons(gap, &workflows, Some(&wakeup), 0);
        let told = native_continuation(cause, &moved, &addons, false);
        assert_eq!(told, plain + &addons);
        assert!(
            told.contains(
                " The restart was asked for at 1970-01-01T00:00:00Z and this session started at \
                1970-01-01T00:00:11Z, 11 seconds later: a cron job due in between may not have fired."
            ),
            "{told}"
        );
        assert!(
            told.contains(
                " These workflows were cut off: wf_abc-123 (review-all). Their journals are kept; \
                check what is done before you run them again."
            ),
            "{told}"
        );
        assert_eq!(told.matches("did not carry over").count(), 1);
        assert!(told.contains("check the deploy"), "{told}");
    }

    /// A Host that settled on `turn_failure` (none: an error with no reason)
    /// as episode `attention`.
    fn settled(attention: &str, turn_failure: Option<&str>) -> HmuxSessionInspection {
        let mut state = serde_json::json!({
            "activity": "waiting",
            "attention": "error",
            "attention_id": attention,
        });
        if let Some(reason) = turn_failure {
            state["turn_failure"] = reason.into();
        }
        observed("terminal-1", state)
    }

    /// A Host of `terminal_epoch` whose agent is at work, or at rest.
    fn running_turn(terminal_epoch: &str, working: bool) -> HmuxSessionInspection {
        observed(
            terminal_epoch,
            serde_json::json!({
                "activity": if working { "working" } else { "waiting" },
                "attention": "none",
                "attention_id": null,
            }),
        )
    }

    /// A Host of `terminal_epoch` whose agent stands at `agent`'s activity
    /// and attention.
    fn observed(terminal_epoch: &str, agent: serde_json::Value) -> HmuxSessionInspection {
        let mut state = serde_json::json!({
            "terminal_epoch": terminal_epoch,
            "revision": "3",
            "observed_through_output_seq": "9",
            "lifecycle": "running",
            "turn_completed_count": "1",
        });
        for (field, value) in agent.as_object().unwrap() {
            state[field] = value.clone();
        }
        serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "session_id": "session-1",
            "workspace_id": "workspace-1",
            "session_class": "managed",
            "lifecycle": "ready",
            "provider_id": "antigravity",
            "runner_principal": "runner-1",
            "runner_instance": "instance-1",
            "channel_epoch": "1",
            "host_instance_id": "host-1",
            "terminal_epoch": terminal_epoch,
            "output_seq": "9",
            "health": "healthy",
            "capabilities": [
                hmux_session_protocol::AGENT_STATE_REPORT_TURN_FAILURE_CAPABILITY,
                hmux_session_protocol::MANAGED_PROVIDER_SCHEDULED_WORK_STOP_CAPABILITY,
            ],
            "controllerInputPending": false,
            "agentRuntimeState": state,
        }))
        .unwrap()
    }

    fn recorded(reason: AgentTurnFailureReasonV1) -> AgentNativeTurnFailureV1 {
        AgentNativeTurnFailureV1 {
            terminal_epoch: "terminal-1".into(),
            attention_id: "attention-3".into(),
            reason,
            observed_at_ms: 200,
            turn_completed_count: Some(1),
            limit_resets_at_ms: Some(10_000),
            source_credential_generation: None,
            go_on_window: None,
        }
    }

    /// A typed failure needs the Host's own reason. A usage limit of a
    /// provider that reports quotas per group of models also stands while
    /// the same episode shows an error with no reason, from the record a
    /// typed limit writes too, so an older backend reads every such record.
    #[test]
    fn the_host_still_shows_the_recorded_failure_only_in_its_own_episode() {
        let codex = ProviderIdV1::new("codex").unwrap();
        let agy = ProviderIdV1::new("antigravity").unwrap();
        let limit = recorded(AgentTurnFailureReasonV1::UsageLimit);
        let limited = settled("attention-3", Some("usage_limit"));
        let untyped = settled("attention-3", None);
        for provider in [&codex, &agy] {
            assert!(shows_failure(&limited, provider, &limit));
            assert!(!shows_failure(
                &settled("attention-3", Some("rate_limit")),
                provider,
                &limit
            ));
            // Another episode is another failure.
            assert!(!shows_failure(
                &settled("attention-4", None),
                provider,
                &limit
            ));
            assert!(!shows_failure(
                &settled("attention-4", Some("usage_limit")),
                provider,
                &limit
            ));
        }
        assert!(!shows_failure(&untyped, &codex, &limit));
        assert!(shows_failure(&untyped, &agy, &limit));
        // Only a usage limit is a group's limit.
        let signed_out = recorded(AgentTurnFailureReasonV1::AuthenticationFailed);
        assert!(!shows_failure(&untyped, &agy, &signed_out));
        // The record names no group: its stored shape is the typed limit's.
        let stored = serde_json::to_value(&limit).unwrap();
        assert!(stored.get("limitGroup").is_none(), "{stored}");
    }

    /// A turn in the failure's own terminal, such as a cron prompt Claude
    /// Code takes up at its limit and drops (#2466), decides nothing: the
    /// turn's end does. The same stop again lets the attempt go on; a turn
    /// that finished, another failure or another terminal supersedes it.
    #[test]
    fn a_turn_in_the_failures_terminal_leaves_the_attempt_to_the_turns_end() {
        let codex = ProviderIdV1::new("codex").unwrap();
        let limit = recorded(AgentTurnFailureReasonV1::UsageLimit);
        let may_start = |host: HmuxSessionInspection| native_may_start(&host, &codex, &limit);
        assert_eq!(
            may_start(running_turn("terminal-1", true)),
            MayStartV1::Undecided
        );
        assert_eq!(
            may_start(settled("attention-3", Some("usage_limit"))),
            MayStartV1::Yes
        );
        assert_eq!(
            may_start(running_turn("terminal-1", false)),
            MayStartV1::Superseded
        );
        assert_eq!(
            may_start(settled("attention-4", Some("usage_limit"))),
            MayStartV1::Superseded
        );
        assert_eq!(
            may_start(running_turn("terminal-2", true)),
            MayStartV1::Superseded
        );
        // The Host publishes what a turn left in the background as work of
        // its own: work that runs holds the attempt, while a turn that left
        // only scheduled prompts is over.
        let left = |scheduled_only: bool| {
            observed(
                "terminal-1",
                serde_json::json!({
                    "activity": "working",
                    "attention": "none",
                    "attention_id": null,
                    "background_work": true,
                    "scheduled_only": scheduled_only,
                }),
            )
        };
        assert_eq!(may_start(left(false)), MayStartV1::Undecided);
        assert_eq!(may_start(left(true)), MayStartV1::Superseded);
    }

    /// The Host raises the confirmation of a sign-in over the failure it
    /// stands on, and shows that failure again once it is answered. So the
    /// dialog decides nothing, while a question the provider asks does.
    #[test]
    fn a_dialog_in_the_failures_terminal_leaves_the_attempt_to_its_answer() {
        let codex = ProviderIdV1::new("codex").unwrap();
        let limit = recorded(AgentTurnFailureReasonV1::UsageLimit);
        let waiting = |terminal_epoch: &str, input_reason: Option<&str>| {
            let mut state = serde_json::json!({
                "activity": "waiting",
                "attention": "input_required",
                "attention_id": "attention-4",
            });
            if let Some(reason) = input_reason {
                state["input_reason"] = reason.into();
            }
            native_may_start(&observed(terminal_epoch, state), &codex, &limit)
        };
        assert_eq!(
            waiting("terminal-1", Some("terminal_dialog")),
            MayStartV1::Undecided
        );
        assert_eq!(
            waiting("terminal-2", Some("terminal_dialog")),
            MayStartV1::Superseded
        );
        assert_eq!(waiting("terminal-1", None), MayStartV1::Superseded);
    }
}
