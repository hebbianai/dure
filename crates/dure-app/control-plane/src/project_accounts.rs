//! Backend owner for per-project allowed account sets (#4643, #3734).
//!
//! Reads private per-project records from `dure_provider_profile::project_accounts`,
//! serves read-only operations (`project_accounts.get`, `project_accounts.list`)
//! and signed remote writes (`project_accounts.set`, `project_accounts.clear`),
//! and funnels every automatic account choice, launch, cloud start/resume,
//! recovery move, cross-provider move, helper start, and project move through
//! the single pure decision owner in `dure_app::project_accounts`.
//!
//! Local backends have NO unsigned write operation: locally, the desktop app's
//! main window writes the private file directly. Remote servers write only on
//! a request signed by the app key stored in `hub-answers-key.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use dure_app::{
    AccountMoveBoundaryRequestV1, AccountMoveBoundaryV1, AgentExecutionProfileV1, AgentIdV1,
    AgentSpawnJournalStore as _, AgentSpawnParentAgentV1, AgentSpawnParentV1, DomainStore as _,
    EffectiveAccountSetV1, GoOnProviderInputsV1, MAX_PROJECT_ALLOWED_ACCOUNTS_V1,
    PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1, PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
    PROJECT_ACCOUNTS_SCHEMA_VERSION_V1, PROJECT_ACCOUNTS_UNREADABLE_CODE_V1,
    PROVIDER_DEFAULT_ACCOUNT_ID_V1, ProjectAccountDecisionV1, ProjectAllowedAccountV1,
    ProjectAllowedAccountsRecordV1, ProjectIdV1, ProjectMoveCheckV1,
    ProviderCredentialProfileStore as _, ProviderCredentialProfileV1, ProviderIdV1,
    ProviderRecoveryAccountIdentitiesV1, ProviderRecoveryAccountV1, ProviderRecoveryPolicyV1,
    ProviderRecoveryStore as _, allowed_recovery_accounts, decide_account_move,
    decide_account_start, effective_recovery_policy, project_move_allowed_without_person,
    provider_reports_account_identity,
};
use dure_phone_hub::signed_answers::{
    SignedProjectAccount, project_accounts_clear_bytes, project_accounts_set_bytes,
};
use dure_provider_profile::{
    ProjectAccountsStorageErrorV1, clear_project_accounts, list_project_accounts,
    read_project_accounts, write_project_accounts,
};
use dure_team::identity::{PublicKey, Signature};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::phone_hub::signed_answers::{GoesBy, goes_by};
use crate::{BackendDispatchError, ServiceState, now_ms, private_record, team};

pub(crate) const GET: &str = "project_accounts.get";
pub(crate) const LIST: &str = "project_accounts.list";
pub(crate) const SET: &str = "project_accounts.set";
pub(crate) const CLEAR: &str = "project_accounts.clear";

/// Monotonic timestamp ledger per app public key for signed remote writes.
const LAST_FILE: &str = "project-accounts-last.json";
const LIFETIME: Duration = Duration::from_secs(5 * 60);
const MAX_ANCESTOR_HOPS: usize = 16;

const INVALID: &str = "project_accounts_request_invalid";
const NO_KEY: &str = "project_accounts_no_key";
const OTHER_APP: &str = "project_accounts_other_app";
const NOT_SIGNED: &str = "project_accounts_not_signed";
const EXPIRED: &str = "project_accounts_answer_expired";
const USED: &str = "project_accounts_answer_used";
const NOT_WRITTEN: &str = "project_accounts_not_written";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Signed {
    at_ms: u64,
    key: PublicKey,
    signature: Signature,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GetBody {
    schema_version: u16,
    project_id: ProjectIdV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListBody {
    schema_version: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetBody {
    schema_version: u16,
    project_id: ProjectIdV1,
    accounts: Vec<ProjectAllowedAccountV1>,
    signed: Signed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClearBody {
    schema_version: u16,
    project_id: ProjectIdV1,
    signed: Signed,
}

fn parse<T: DeserializeOwned>(
    body: &Value,
    version: impl FnOnce(&T) -> u16,
) -> Result<T, BackendDispatchError> {
    let body = serde_json::from_value(body.clone()).map_err(|_| INVALID.to_string())?;
    if version(&body) != PROJECT_ACCOUNTS_SCHEMA_VERSION_V1 {
        return Err(INVALID.into());
    }
    Ok(body)
}

fn unreadable_error(
    project_id: &ProjectIdV1,
    error: impl std::fmt::Display,
) -> BackendDispatchError {
    BackendDispatchError::retry_same(
        PROJECT_ACCOUNTS_UNREADABLE_CODE_V1,
        &format!(
            "Could not read the allowed account set for project \"{}\": {error}. Nothing was \
             stopped or changed; automatic account choices for this project are held until the \
             record can be read.",
            project_id.as_str()
        ),
    )
}

fn not_allowed_error(detail: &str) -> BackendDispatchError {
    BackendDispatchError::terminal(PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1).with_message(detail)
}

fn not_written_error(error: impl std::fmt::Display) -> BackendDispatchError {
    BackendDispatchError::from(NOT_WRITTEN).with_message(&error.to_string())
}

pub(crate) fn not_allowed_for_set(
    set: &EffectiveAccountSetV1,
    cross_project_helper: bool,
) -> BackendDispatchError {
    if cross_project_helper {
        not_allowed_error(
            "No shared account is allowed by both the parent agent's project and the \
             target project (or the chosen account is outside their shared set). Only the \
             person in the Dure app can change a project's allowed accounts. Nothing was \
             started.",
        )
    } else if set.has_empty_restriction() {
        not_allowed_error(
            "This project's allowed account set is empty, so no account can run agents \
             for it. Only the person in the Dure app can change a project's allowed \
             accounts. Nothing was started or changed.",
        )
    } else {
        not_allowed_error(
            "That account is not in this project's allowed account set (or its provider \
             account could not be identified). Only the person in the Dure app can widen \
             a project's allowed accounts. Nothing was started or changed.",
        )
    }
}

fn move_widens_error(source: &ProjectIdV1, target: &ProjectIdV1) -> BackendDispatchError {
    BackendDispatchError::terminal(PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1).with_message(&format!(
        "Project \"{}\" allows accounts that project \"{}\" does not allow. Only the person \
         in the Dure app can move an agent to a wider account set. Nothing was stopped or moved.",
        target.as_str(),
        source.as_str()
    ))
}

fn refused(code: &str, why: &str) -> BackendDispatchError {
    BackendDispatchError::terminal(code).with_message(why)
}

struct Fresh {
    path: std::path::PathBuf,
    last: BTreeMap<String, u64>,
}

fn fresh(
    state: &ServiceState,
    signed: &Signed,
    bytes: &[u8],
) -> Result<Fresh, BackendDispatchError> {
    match goes_by(&state.home, &signed.key) {
        GoesBy::ThisApp => {}
        GoesBy::OtherApp => {
            return Err(refused(OTHER_APP, "This server goes by another Dure app."));
        }
        GoesBy::Nobody => {
            return Err(refused(
                NO_KEY,
                "No Dure app put its key on this server yet.",
            ));
        }
    }
    if !team::holds(&signed.key, bytes, &signed.signature) {
        return Err(BackendDispatchError::terminal(NOT_SIGNED));
    }
    let now = now_ms().map_err(|error| BackendDispatchError::from(error.to_string()))?;
    let apart = u64::try_from(now).unwrap_or(0).abs_diff(signed.at_ms);
    if u128::from(apart) > LIFETIME.as_millis() {
        return Err(refused(
            EXPIRED,
            "The signed request took too long to arrive, or the clocks differ by more than 5 minutes.",
        ));
    }
    let path = state.home.join(LAST_FILE);
    let last: BTreeMap<String, u64> = private_record::read(&path)
        .map_err(not_written_error)?
        .map(|bytes| serde_json::from_slice(&bytes))
        .transpose()
        .map_err(not_written_error)?
        .unwrap_or_default();
    if last
        .get(&signed.key.to_string())
        .is_some_and(|last| *last >= signed.at_ms)
    {
        return Err(refused(
            USED,
            "This server already applied this signed request or a later one.",
        ));
    }
    Ok(Fresh { path, last })
}

impl Fresh {
    fn count(mut self, signed: &Signed) -> Result<(), BackendDispatchError> {
        self.last.insert(signed.key.to_string(), signed.at_ms);
        private_record::write(&self.path, &self.last).map_err(not_written_error)
    }
}

/// Reads the allowed account set for a single project (without parent
/// intersection). Returns retryable `project_accounts_unreadable` if the
/// record exists and cannot be read.
pub(crate) fn read_record_for_project(
    state: &ServiceState,
    project_id: &ProjectIdV1,
) -> Result<Option<ProjectAllowedAccountsRecordV1>, BackendDispatchError> {
    read_project_accounts(&state.home, project_id)
        .map_err(|error| unreadable_error(project_id, error))
}

/// Effective account set for a single project.
pub(crate) fn effective_set_for_project(
    state: &ServiceState,
    project_id: &ProjectIdV1,
) -> Result<EffectiveAccountSetV1, BackendDispatchError> {
    Ok(EffectiveAccountSetV1::from_record(read_record_for_project(
        state, project_id,
    )?))
}

/// Project ID currently owning `agent_id`, if recorded in the store.
pub(crate) async fn project_id_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Option<ProjectIdV1>, BackendDispatchError> {
    let Some(agent) = state
        .store
        .agent(agent_id)
        .await
        .map_err(|error| BackendDispatchError::from(error.to_string()))?
    else {
        return Ok(None);
    };
    let Some(workspace) = state
        .store
        .workspace(&agent.workspace_id)
        .await
        .map_err(|error| BackendDispatchError::from(error.to_string()))?
    else {
        return Ok(None);
    };
    Ok(Some(workspace.project_id))
}

/// Effective account set for an existing agent: intersects the agent's own
/// project set with every ancestor agent's project set along its spawn chain
/// (bounded to [`MAX_ANCESTOR_HOPS`]).
pub(crate) async fn effective_set_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<EffectiveAccountSetV1, BackendDispatchError> {
    let mut set = EffectiveAccountSetV1::Unrestricted;
    let mut visited = BTreeSet::new();
    let mut current = Some(agent_id.clone());
    for _ in 0..=MAX_ANCESTOR_HOPS {
        let Some(id) = current.take() else {
            break;
        };
        if !visited.insert(id.clone()) {
            break;
        }
        let workspace_project = project_id_for_agent(state, &id).await?;
        if let Some(project_id) = &workspace_project {
            let project_set = effective_set_for_project(state, project_id)?;
            set = set.intersect(project_set);
        }
        let receipt = state
            .store
            .agent_spawn_receipt_by_agent_id(&id)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        if let Some(receipt) = receipt {
            // Fall back to the spawn receipt's project when no workspace row
            // exists yet (for example, before apply commits the workspace).
            if workspace_project.is_none() {
                let spawn_set = effective_set_for_project(state, &receipt.plan.request.project_id)?;
                set = set.intersect(spawn_set);
            }
            if let Some(parent_agent) = receipt.plan.request.parent_agent {
                current = Some(parent_agent.agent_id);
            } else if let Some(parent_session) = receipt.plan.request.parent {
                current = crate::agent_spawn_parents::session_agent(&state.store, &parent_session)
                    .await
                    .map_err(BackendDispatchError::from)?;
            }
        }
    }
    Ok(set)
}

/// Effective account set for a new agent start in `project_id`: intersects
/// `project_id`'s set with the parent agent's effective set when started as a
/// helper.
pub(crate) async fn effective_set_for_start(
    state: &ServiceState,
    project_id: &ProjectIdV1,
    parent_agent: Option<&AgentSpawnParentAgentV1>,
    parent_session: Option<&AgentSpawnParentV1>,
) -> Result<EffectiveAccountSetV1, BackendDispatchError> {
    let target_set = effective_set_for_project(state, project_id)?;
    let parent_id = match parent_agent {
        Some(parent) => Some(parent.agent_id.clone()),
        None => match parent_session {
            Some(session) => crate::agent_spawn_parents::session_agent(&state.store, session)
                .await
                .map_err(BackendDispatchError::from)?,
            None => None,
        },
    };
    let Some(parent_id) = parent_id else {
        return Ok(target_set);
    };
    let parent_set = effective_set_for_agent(state, &parent_id).await?;
    Ok(parent_set.intersect(target_set))
}

/// Observes provider account + organization identities (`group_identity`) for
/// `provider_id`'s default login, every registered profile, and any `extra`
/// logins. Performs no reads for providers that do not report account
/// identities.
pub(crate) async fn observe_identities(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    registered: &[ProviderCredentialProfileV1],
    extra: &[&AgentExecutionProfileV1],
    observed_at_ms: i64,
) -> ProviderRecoveryAccountIdentitiesV1 {
    if !provider_reports_account_identity(provider_id) {
        return ProviderRecoveryAccountIdentitiesV1::default();
    }
    let mut identities = state
        .credential_profiles
        .observe_all_provider_identities(provider_id, registered, observed_at_ms)
        .await;
    for login in extra {
        if identities.account_for_login(login, registered).is_some()
            || login.unclaimed_reference_id().is_some()
        {
            continue;
        }
        if let Some(obs) = state
            .credential_profiles
            .observe_profile_login(provider_id, login, observed_at_ms)
            .await
        {
            identities.insert_login(login, obs.group_identity.as_deref());
        }
    }
    identities
}

/// Checks whether starting, switching, or resuming an agent on
/// `(provider_id, login)` is allowed by `set`.
pub(crate) async fn check_account_start(
    state: &ServiceState,
    set: &EffectiveAccountSetV1,
    provider_id: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    observed_at_ms: i64,
    cross_project_helper: bool,
) -> Result<(), BackendDispatchError> {
    if !set.is_restricted() {
        return Ok(());
    }
    let registered = state
        .store
        .provider_credential_profiles(provider_id)
        .await
        .map_err(|error| {
            BackendDispatchError::retry_same(
                "provider_credential_profile_store_failed",
                &format!(
                    "Could not read registered accounts to check this project's account set: {error}"
                ),
            )
        })?;
    let identities =
        observe_identities(state, provider_id, &registered, &[login], observed_at_ms).await;
    match decide_account_start(set, provider_id, login, &registered, &identities) {
        ProjectAccountDecisionV1::Allowed => Ok(()),
        ProjectAccountDecisionV1::OutsideProjectSet => {
            Err(not_allowed_for_set(set, cross_project_helper))
        }
    }
}

/// Whether `attempt` is still permitted under `policy`, enforcing exact target
/// account membership for `go_on_with` targets when `project_set` is
/// restricted (so tightening a project's cross-provider accounts withdraws
/// removed targets immediately).
#[must_use]
pub(crate) fn attempt_permitted_by(
    attempt: &dure_app::AgentRecoveryAttemptV1,
    policy: &ProviderRecoveryPolicyV1,
    project_set: &EffectiveAccountSetV1,
) -> bool {
    if !attempt.permitted_by(policy) {
        return false;
    }
    if project_set.is_restricted()
        && let Some(target) = attempt.target()
        && target.profile.provider_id != policy.provider_id
    {
        return policy
            .go_on_with
            .iter()
            .any(|account| account.profile == target.profile);
    }
    true
}

/// Shared recovery hold derivation for an Agent whose project may carry a
/// restricted account set. Used by `agent_recovery.read`,
/// `agent_recovery.waits`, and `phone_hub::recovery`.
///
/// Only reports `ProjectAccounts` when:
/// - the agent's project has a restricted set,
/// - the attempt has no target and was not superseded or pinned,
/// - the provider's recovery switching is enabled, AND
/// - either the project set leaves no other registered account besides the
///   agent's current login (e.g. empty `[]` or single-account set), or an
///   outside account was explicitly refused.
///
/// When a multi-account project set had other allowed accounts and all of
/// them were full or signed out (`unusable_targets`), returns `None` rather
/// than misreporting `ProjectAccounts`.
pub(crate) async fn recovery_hold_for_attempt(
    state: &ServiceState,
    attempt: &dure_app::AgentRecoveryAttemptV1,
    base_hold: Option<dure_app::AgentRecoveryHoldV1>,
    observed_at_ms: i64,
) -> Option<dure_app::AgentRecoveryHoldV1> {
    if attempt.target().is_some()
        || matches!(
            attempt.stopped(),
            Some(dure_app::AgentRecoveryStopV1::Superseded)
        )
        || matches!(base_hold, Some(dure_app::AgentRecoveryHoldV1::Pinned))
    {
        return base_hold;
    }
    let Ok((set, effective_policy)) = effective_recovery_policy_for_agent(
        state,
        attempt.agent_id(),
        attempt.provider_id(),
        observed_at_ms,
    )
    .await
    else {
        return base_hold;
    };
    if !set.is_restricted() {
        return base_hold;
    }
    let policy = effective_policy.filter(|policy| policy.enabled)?;
    let source = attempt.source_login();
    let has_other_allowed = policy
        .accounts
        .iter()
        .any(|account| !account.profile.is_login(&source))
        || !policy.go_on_with.is_empty();
    if !has_other_allowed || !attempt.other_organization_targets().is_empty() {
        Some(dure_app::AgentRecoveryHoldV1::ProjectAccounts)
    } else {
        None
    }
}

/// Single check for cross-provider or same-provider move boundaries, delegating
/// to `dure_app::decide_account_move`.
pub(crate) fn check_move_boundary(
    request: AccountMoveBoundaryRequestV1<'_>,
) -> AccountMoveBoundaryV1 {
    decide_account_move(request)
}

/// Builds the effective recovery policy for `agent_id` on `provider_id`.
///
/// Returns:
/// - `Ok((EffectiveAccountSetV1::Unrestricted, None))` when no project set
///   applies (caller uses global policy as-is).
/// - `Ok((EffectiveAccountSetV1::Restricted(_), Some(effective_policy)))` when
///   a project set applies and a global policy exists for `provider_id`.
/// - `Ok((EffectiveAccountSetV1::Restricted(_), None))` when a project set
///   applies and no global policy exists for `provider_id`.
/// - `Err(project_accounts_unreadable)` when the project's private record is
///   corrupt or unreadable (fail closed, retryable).
pub(crate) async fn effective_recovery_policy_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    provider_id: &ProviderIdV1,
    observed_at_ms: i64,
) -> Result<(EffectiveAccountSetV1, Option<ProviderRecoveryPolicyV1>), BackendDispatchError> {
    let set = effective_set_for_agent(state, agent_id).await?;
    if !set.is_restricted() {
        return Ok((set, None));
    }
    let global_policy = state
        .store
        .provider_recovery_policy(provider_id)
        .await
        .map_err(|error| BackendDispatchError::from(error.to_string()))?;
    let Some(global_policy) = global_policy else {
        return Ok((set, None));
    };
    let effective = build_effective_policy(state, &set, &global_policy, observed_at_ms).await?;
    Ok((set, Some(effective)))
}

/// Builds an effective recovery policy for `set` over `global_policy` (used by
/// both recovery and Auto account selection).
pub(crate) async fn build_effective_policy(
    state: &ServiceState,
    set: &EffectiveAccountSetV1,
    global_policy: &ProviderRecoveryPolicyV1,
    observed_at_ms: i64,
) -> Result<ProviderRecoveryPolicyV1, BackendDispatchError> {
    if !set.is_restricted() {
        return Ok(global_policy.clone());
    }
    let provider_id = &global_policy.provider_id;
    let registered = state
        .store
        .provider_credential_profiles(provider_id)
        .await
        .map_err(|error| BackendDispatchError::from(error.to_string()))?;
    let names = state
        .store
        .provider_account_names(provider_id)
        .await
        .map_err(|error| BackendDispatchError::from(error.to_string()))?;
    let identities = observe_identities(state, provider_id, &registered, &[], observed_at_ms).await;

    let mut other_provider_ids = BTreeSet::new();
    for account in &global_policy.go_on_with {
        if account.profile.provider_id != *provider_id {
            other_provider_ids.insert(account.profile.provider_id.clone());
        }
    }
    let mut other_data = Vec::with_capacity(other_provider_ids.len());
    for other_provider in other_provider_ids {
        let other_registered = state
            .store
            .provider_credential_profiles(&other_provider)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        let other_names = state
            .store
            .provider_account_names(&other_provider)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        let other_identities = observe_identities(
            state,
            &other_provider,
            &other_registered,
            &[],
            observed_at_ms,
        )
        .await;
        other_data.push((
            other_provider,
            other_registered,
            other_names,
            other_identities,
        ));
    }
    let go_on_inputs: Vec<GoOnProviderInputsV1<'_>> = other_data
        .iter()
        .map(|(prov, reg, names, ids)| GoOnProviderInputsV1 {
            provider_id: prov,
            registered: reg,
            names,
            identities: ids,
        })
        .collect();
    Ok(effective_recovery_policy(
        set,
        global_policy,
        &registered,
        &names,
        &identities,
        &go_on_inputs,
    ))
}

/// All registered accounts (plus `"default"` when `include_default` is true
/// and allowed) of `provider_id` that `set` permits for a start.
pub(crate) async fn allowed_start_logins(
    state: &ServiceState,
    set: &EffectiveAccountSetV1,
    provider_id: &ProviderIdV1,
    preferred: &[ProviderRecoveryAccountV1],
    include_default: bool,
    observed_at_ms: i64,
) -> Result<Vec<(AgentExecutionProfileV1, Option<ProviderRecoveryAccountV1>)>, BackendDispatchError>
{
    let registered = state
        .store
        .provider_credential_profiles(provider_id)
        .await
        .map_err(|error| BackendDispatchError::from(error.to_string()))?;
    let names = state
        .store
        .provider_account_names(provider_id)
        .await
        .map_err(|error| BackendDispatchError::from(error.to_string()))?;
    let identities = observe_identities(state, provider_id, &registered, &[], observed_at_ms).await;
    let accounts = allowed_recovery_accounts(
        set,
        provider_id,
        preferred,
        &registered,
        &names,
        &identities,
    );
    let mut logins: Vec<(AgentExecutionProfileV1, Option<ProviderRecoveryAccountV1>)> = accounts
        .into_iter()
        .map(|account| (account.execution_profile(), Some(account)))
        .collect();
    if include_default
        && decide_account_start(
            set,
            provider_id,
            &AgentExecutionProfileV1::ProviderDefault,
            &registered,
            &identities,
        )
        .is_allowed()
    {
        // Only add ProviderDefault when no registered account already covers
        // the exact same observed provider identity, or if no registered
        // accounts matched.
        let default_identity = identities.account_of(PROVIDER_DEFAULT_ACCOUNT_ID_V1);
        let duplicate = default_identity.is_some()
            && logins.iter().any(|(login, _)| {
                identities.account_for_login(login, &registered) == default_identity
            });
        if !duplicate {
            logins.push((AgentExecutionProfileV1::ProviderDefault, None));
        }
    }
    Ok(logins)
}

/// Enforces the `project_move` boundary for CLI/agent requests:
/// `new_project_set ⊆ effective_agent_set` AND `new_project_set` allows the
/// agent's current login.
pub(crate) async fn check_project_move(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    source_project_id: &ProjectIdV1,
    target_project_id: &ProjectIdV1,
    current_provider: &ProviderIdV1,
    current_login: &AgentExecutionProfileV1,
    observed_at_ms: i64,
) -> Result<(), BackendDispatchError> {
    let old_set = effective_set_for_agent(state, agent_id).await?;
    let new_set = effective_set_for_project(state, target_project_id)?;
    if !old_set.is_restricted() && !new_set.is_restricted() {
        return Ok(());
    }
    let mut providers = BTreeSet::new();
    providers.insert(current_provider.clone());
    for set in [&old_set, &new_set] {
        if let Some(lists) = set.restrictions() {
            for entries in lists {
                for entry in entries {
                    providers.insert(entry.provider_id.clone());
                }
            }
        }
    }
    let mut registered_by_provider = BTreeMap::new();
    let mut identities_by_provider = BTreeMap::new();
    for provider in providers {
        let registered = state
            .store
            .provider_credential_profiles(&provider)
            .await
            .map_err(|error| BackendDispatchError::from(error.to_string()))?;
        let extra: Vec<&AgentExecutionProfileV1> = if provider == *current_provider {
            vec![current_login]
        } else {
            Vec::new()
        };
        let identities =
            observe_identities(state, &provider, &registered, &extra, observed_at_ms).await;
        registered_by_provider.insert(provider.clone(), registered);
        identities_by_provider.insert(provider, identities);
    }
    match project_move_allowed_without_person(
        &old_set,
        &new_set,
        current_provider,
        current_login,
        &registered_by_provider,
        &identities_by_provider,
    ) {
        ProjectMoveCheckV1::Allowed => Ok(()),
        ProjectMoveCheckV1::WidensAccountSet => {
            Err(move_widens_error(source_project_id, target_project_id))
        }
        ProjectMoveCheckV1::CurrentAccountNotAllowed => Err(not_allowed_error(&format!(
            "This agent's current account is not allowed for project \"{}\". Only the person in \
             the Dure app can change a project's allowed accounts. Nothing was stopped or moved.",
            target_project_id.as_str()
        ))),
    }
}

/// Lists open agents in `project_id` whose current account is outside `set`,
/// without stopping or moving any of them.
async fn outside_agents(
    state: &ServiceState,
    project_id: &ProjectIdV1,
    set: &EffectiveAccountSetV1,
    observed_at_ms: i64,
) -> Result<Vec<Value>, BackendDispatchError> {
    if !set.is_restricted() {
        return Ok(Vec::new());
    }
    let selections = state
        .store
        .open_project_agent_selections(project_id)
        .await
        .map_err(|error| BackendDispatchError::from(error.to_string()))?;
    if selections.is_empty() {
        return Ok(Vec::new());
    }
    let mut cache: BTreeMap<
        ProviderIdV1,
        (
            Vec<ProviderCredentialProfileV1>,
            ProviderRecoveryAccountIdentitiesV1,
        ),
    > = BTreeMap::new();
    let mut outside = Vec::new();
    for (display_name, selection) in selections {
        let provider_id = &selection.provider_id;
        if !cache.contains_key(provider_id) {
            let registered = state
                .store
                .provider_credential_profiles(provider_id)
                .await
                .map_err(|error| BackendDispatchError::from(error.to_string()))?;
            let identities =
                observe_identities(state, provider_id, &registered, &[], observed_at_ms).await;
            cache.insert(provider_id.clone(), (registered, identities));
        }
        let (registered, identities) = &cache[provider_id];
        if !decide_account_start(
            set,
            provider_id,
            &selection.execution_profile,
            registered,
            identities,
        )
        .is_allowed()
        {
            outside.push(json!({
                "agentId": selection.agent_id,
                "displayName": display_name,
                "providerId": selection.provider_id,
                "accountId": selection.execution_profile.reference_id().unwrap_or(PROVIDER_DEFAULT_ACCOUNT_ID_V1),
            }));
        }
    }
    Ok(outside)
}

/// Read-only `project_accounts.get`: returns the project's allowed account set
/// (or unrestricted) plus any open agents currently running outside the set.
pub(crate) async fn get(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let GetBody { project_id, .. } = parse(body, |body: &GetBody| body.schema_version)?;
    let record = read_record_for_project(state, &project_id)?;
    let set = EffectiveAccountSetV1::from_record(record.clone());
    let observed_at_ms = now_ms().unwrap_or(0);
    let outside = outside_agents(state, &project_id, &set, observed_at_ms).await?;
    let mut response = json!({
        "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        "projectId": project_id,
        "restricted": record.is_some(),
        "accounts": record.as_ref().map(|r| r.accounts.as_slice()).unwrap_or(&[]),
        "outsideAgents": outside,
    });
    if let Some(record) = record {
        response["updatedAtMs"] = json!(record.updated_at_ms);
    }
    Ok(response)
}

/// Read-only `project_accounts.list`: lists all restricted project records and
/// any unreadable files without letting one damaged project hide others.
pub(crate) async fn list(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let ListBody { .. } = parse(body, |body: &ListBody| body.schema_version)?;
    let (records, unreadable) = list_project_accounts(&state.home).map_err(|error| {
        BackendDispatchError::retry_same(PROJECT_ACCOUNTS_UNREADABLE_CODE_V1, &error.to_string())
    })?;
    let projects: Vec<Value> = records
        .into_iter()
        .map(|record| {
            json!({
                "projectId": record.project_id,
                "restricted": true,
                "accounts": record.accounts,
                "updatedAtMs": record.updated_at_ms,
            })
        })
        .collect();
    let unreadable: Vec<Value> = unreadable
        .into_iter()
        .map(|entry| json!({ "fileName": entry.file_name, "error": entry.error }))
        .collect();
    Ok(json!({
        "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        "projects": projects,
        "unreadable": unreadable,
    }))
}

/// Signed remote write `project_accounts.set`: writes a project's private
/// allowed account set record ONLY when signed by the app key stored in
/// `hub-answers-key.json`. Refused without a key so local backends never write
/// unsigned.
pub(crate) async fn set(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let SetBody {
        project_id,
        accounts,
        signed,
        ..
    } = parse(body, |body: &SetBody| body.schema_version)?;
    if accounts.len() > MAX_PROJECT_ALLOWED_ACCOUNTS_V1 {
        return Err(INVALID.into());
    }
    for account in &accounts {
        account.validate().map_err(|_| INVALID.to_string())?;
    }
    let signed_accounts: Vec<SignedProjectAccount<'_>> = accounts
        .iter()
        .map(|account| SignedProjectAccount {
            provider_id: account.provider_id.as_str(),
            account_id: account.account_id.as_str(),
            provider_identity: account.provider_identity.as_deref(),
        })
        .collect();
    let bytes = project_accounts_set_bytes(
        &state.scope_id,
        project_id.as_str(),
        &signed_accounts,
        signed.at_ms,
    );
    let _one = state.folder_questions.signed.lock().await;
    let answer = fresh(state, &signed, &bytes)?;
    let updated_at_ms = i64::try_from(signed.at_ms).map_err(|_| INVALID.to_string())?;
    let mut record = ProjectAllowedAccountsRecordV1 {
        schema_version: PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        project_id: project_id.clone(),
        accounts,
        updated_at_ms,
    };
    record.validate().map_err(|_| INVALID.to_string())?;
    record.normalize();
    answer.count(&signed)?;
    write_project_accounts(&state.home, &record).map_err(|error| match error {
        ProjectAccountsStorageErrorV1::Invalid(msg) => refused(INVALID, &msg),
        other => not_written_error(other),
    })?;
    let set = EffectiveAccountSetV1::from_record(Some(record.clone()));
    let observed_at_ms = now_ms().unwrap_or(updated_at_ms);
    let outside = outside_agents(state, &project_id, &set, observed_at_ms).await?;
    Ok(json!({
        "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        "projectId": record.project_id,
        "restricted": true,
        "accounts": record.accounts,
        "updatedAtMs": record.updated_at_ms,
        "outsideAgents": outside,
    }))
}

/// Signed remote write `project_accounts.clear`: removes a project's private
/// account set record (returning it to unrestricted) ONLY when signed by the
/// app key stored in `hub-answers-key.json`.
pub(crate) async fn clear(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let ClearBody {
        project_id, signed, ..
    } = parse(body, |body: &ClearBody| body.schema_version)?;
    let bytes = project_accounts_clear_bytes(&state.scope_id, project_id.as_str(), signed.at_ms);
    let _one = state.folder_questions.signed.lock().await;
    let answer = fresh(state, &signed, &bytes)?;
    answer.count(&signed)?;
    let cleared = clear_project_accounts(&state.home, &project_id).map_err(not_written_error)?;
    Ok(json!({
        "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        "projectId": project_id,
        "restricted": false,
        "cleared": cleared,
    }))
}
