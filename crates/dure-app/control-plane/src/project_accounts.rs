//! Backend owner for per-project allowed account sets (#4643, #3734).
//!
//! Reads private per-project records via `dure_provider_profile::project_accounts`,
//! serves read-only operations (`get`, `list`) and signed remote writes (`set`,
//! `clear`), and funnels every account-picking and boundary site through the
//! pure decision owner in `dure_app::project_accounts`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use dure_app::{AccountKeepRecordV1, KeepRefusal};
use dure_app::{
    AgentExecutionProfileV1, AgentIdV1, AgentSignedOutSwitchV1, AgentSpawnJournalStore as _,
    AgentSpawnParentAgentV1, AgentSpawnParentV1, DomainStore as _, DomainStoreErrorV1,
    EffectiveAccountSetV1, GoOnProviderInputsV1, MAX_PROJECT_ALLOWED_ACCOUNTS_V1,
    PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1, PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
    PROJECT_ACCOUNTS_SCHEMA_VERSION_V1, PROJECT_ACCOUNTS_UNREADABLE_CODE_V1,
    PROVIDER_DEFAULT_ACCOUNT_ID_V1, ProjectAccountDecisionV1, ProjectAllowedAccountV1,
    ProjectAllowedAccountsRecordV1, ProjectIdV1, ProjectMoveCheckV1,
    ProviderCredentialProfileStore as _, ProviderCredentialProfileV1, ProviderIdV1,
    ProviderRecoveryAccountIdentitiesV1, ProviderRecoveryAccountV1, ProviderRecoveryPolicyV1,
    ProviderRecoveryStore as _, allowed_recovery_accounts, decide_account_start,
    effective_recovery_policy, project_accounts_move_current_not_allowed_message,
    project_accounts_move_widens_message, project_accounts_not_allowed_message,
    project_accounts_unreadable_message, project_move_allowed_without_person,
    provider_reports_account_identity,
};
use dure_app_sqlite::{SignedOutSwitchPoliciesV1, SqliteDomainStore};
use dure_phone_hub::signed_answers::{
    SignedManualMoveTarget, SignedProjectAccount, project_accounts_clear_bytes,
    project_accounts_manual_move_bytes, project_accounts_set_bytes,
};
use dure_provider_profile::project_accounts::{list_account_keeps, write_account_keep};
use dure_provider_profile::{
    ManualMovePermitTargetV1, ProjectAccountsStorageErrorV1, clear_project_accounts,
    has_any_project_accounts, list_project_accounts, read_project_accounts,
    verify_manual_move_permit, write_project_accounts,
};
use dure_team::identity::{PublicKey, Signature};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::phone_hub::signed_answers::{SignedAppCodes, SignedAppProof, verify_signed_app};
use crate::provider_credential_profile::ProviderCredentialProfileRegistry;
use crate::{BackendDispatchError, ServiceState, now_ms};

pub(crate) const KEEP_LIST: &str = "account_keeps.list";
pub(crate) const KEEP_SET: &str = "account_keeps.set";
pub(crate) const GET: &str = "project_accounts.get";
pub(crate) const LIST: &str = "project_accounts.list";
pub(crate) const SET: &str = "project_accounts.set";
pub(crate) const CLEAR: &str = "project_accounts.clear";

const MAX_ANCESTOR_HOPS: usize = 256;
const INVALID: &str = "project_accounts_request_invalid";
const NOT_WRITTEN: &str = "project_accounts_not_written";
const SIGNED_CODES: SignedAppCodes = SignedAppCodes {
    last_file: "project-accounts-last.json",
    no_key: "project_accounts_no_key",
    other_app: "project_accounts_other_app",
    not_signed: "project_accounts_not_signed",
    expired: "project_accounts_answer_expired",
    used: "project_accounts_answer_used",
    terminal: true,
};
const KEEP_SIGNED_CODES: SignedAppCodes = SignedAppCodes {
    last_file: "account-keeps-last.json",
    ..SIGNED_CODES
};
const MANUAL_MOVE_SIGNED_CODES: SignedAppCodes = SignedAppCodes {
    last_file: "project-accounts-moves-last.json",
    ..SIGNED_CODES
};

/// Person-confirmed manual-move override proof: a main-window local permit
/// file on this computer, or an app-key signature on a remote server.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum ProjectAccountsManualMoveOverrideV1 {
    LocalPermit {
        token: String,
    },
    Signed {
        #[serde(rename = "atMs")]
        at_ms: u64,
        key: String,
        signature: String,
    },
}

pub(crate) async fn verify_manual_move_override(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    target: &ManualMovePermitTargetV1,
    override_proof: Option<&ProjectAccountsManualMoveOverrideV1>,
    consume: bool,
) -> Result<bool, BackendDispatchError> {
    let Some(proof) = override_proof else {
        return Ok(false);
    };
    match proof {
        ProjectAccountsManualMoveOverrideV1::LocalPermit { token } => {
            let now = now_ms().map_err(|_| "agent_runtime_clock_unavailable")?;
            verify_manual_move_permit(&state.home, token, agent_id, target, now, consume)
                .map_err(|error| not_written_msg(error.to_string()))
        }
        ProjectAccountsManualMoveOverrideV1::Signed {
            at_ms,
            key,
            signature,
        } => {
            let key = PublicKey::parse(key)
                .map_err(|_| BackendDispatchError::terminal(SIGNED_CODES.not_signed))?;
            let signature = Signature::parse(signature)
                .map_err(|_| BackendDispatchError::terminal(SIGNED_CODES.not_signed))?;
            let signed = SignedAppProof {
                at_ms: *at_ms,
                key,
                signature,
            };
            let signed_target = match target {
                ManualMovePermitTargetV1::Account {
                    provider_id,
                    account_id,
                } => SignedManualMoveTarget::Account {
                    provider_id: provider_id.as_str(),
                    account_id: account_id.as_str(),
                },
                ManualMovePermitTargetV1::Project { project_id } => {
                    SignedManualMoveTarget::Project {
                        project_id: project_id.as_str(),
                    }
                }
            };
            let bytes = project_accounts_manual_move_bytes(
                &state.scope_id,
                agent_id.as_str(),
                signed_target,
                signed.at_ms,
            );
            let _one = state.folder_questions.signed.lock().await;
            let answer = verify_signed_app(
                &state.home,
                &signed,
                &bytes,
                &MANUAL_MOVE_SIGNED_CODES,
                not_written_msg,
            )?;
            if consume {
                answer.count(&signed, not_written_msg)?;
            }
            Ok(true)
        }
    }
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
    signed: SignedAppProof,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClearBody {
    schema_version: u16,
    project_id: ProjectIdV1,
    signed: SignedAppProof,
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

fn store_err(error: impl std::fmt::Display) -> BackendDispatchError {
    BackendDispatchError::from(error.to_string())
}

fn not_written_msg(error: String) -> BackendDispatchError {
    BackendDispatchError::from(NOT_WRITTEN).with_message(&error)
}

pub(crate) fn not_allowed_for_set(
    set: &EffectiveAccountSetV1,
    cross_project_helper: bool,
) -> BackendDispatchError {
    BackendDispatchError::terminal(PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1).with_message(
        project_accounts_not_allowed_message(set, cross_project_helper),
    )
}

/// Result of resolving a new agent start's allowed account set.
#[derive(Debug, Default)]
pub(crate) struct StartAccountSet {
    pub(crate) set: EffectiveAccountSetV1,
    /// True only when the parent agent's spawn chain includes a restricted
    /// project whose ID differs from the target project's ID.
    pub(crate) cross_project_helper: bool,
}

/// Fast check whether any per-project account set exists under `home`.
/// Returns `Ok(false)` when no record exists (skipping parent walks), and
/// fails closed with retryable `project_accounts_unreadable` when the folder
/// itself cannot be trusted or read.
pub(crate) fn any_records_exist(home: &Path) -> Result<bool, BackendDispatchError> {
    has_any_project_accounts(home).map_err(|error| {
        BackendDispatchError::retry_same(
            PROJECT_ACCOUNTS_UNREADABLE_CODE_V1,
            &format!(
                "Could not read project account sets: {error}. Nothing was stopped or changed; \
                 automatic account choices are held until the folder can be read."
            ),
        )
    })
}

fn read_record_for_project_in(
    home: &Path,
    project_id: &ProjectIdV1,
) -> Result<Option<ProjectAllowedAccountsRecordV1>, BackendDispatchError> {
    read_project_accounts(home, project_id).map_err(|error| {
        BackendDispatchError::retry_same(
            PROJECT_ACCOUNTS_UNREADABLE_CODE_V1,
            &project_accounts_unreadable_message(project_id, &error),
        )
    })
}

pub(crate) fn read_record_for_project(
    state: &ServiceState,
    project_id: &ProjectIdV1,
) -> Result<Option<ProjectAllowedAccountsRecordV1>, BackendDispatchError> {
    read_record_for_project_in(&state.home, project_id)
}

fn unreadable_keeps(error: ProjectAccountsStorageErrorV1) -> BackendDispatchError {
    BackendDispatchError::retry_same(
        PROJECT_ACCOUNTS_UNREADABLE_CODE_V1,
        &format!("Cannot read account keeps: {error}. Try again."),
    )
}

fn with_keeps(
    home: &Path,
    project: Option<&ProjectIdV1>,
    set: EffectiveAccountSetV1,
) -> Result<EffectiveAccountSetV1, BackendDispatchError> {
    let (records, damaged) = list_account_keeps(home).map_err(unreadable_keeps)?;
    Ok(set.with_keeps(
        project,
        records,
        damaged.into_iter().map(|entry| entry.file_name).collect(),
    ))
}

pub(crate) fn effective_set_in(
    home: &Path,
    project: Option<&ProjectIdV1>,
) -> Result<EffectiveAccountSetV1, BackendDispatchError> {
    let record = project
        .map(|id| read_record_for_project_in(home, id))
        .transpose()?
        .flatten();
    with_keeps(home, project, EffectiveAccountSetV1::from_record(record))
}

pub(crate) fn effective_set_for_project(
    state: &ServiceState,
    project_id: &ProjectIdV1,
) -> Result<EffectiveAccountSetV1, BackendDispatchError> {
    effective_set_in(&state.home, Some(project_id))
}

async fn project_id_for_agent_in(
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<Option<ProjectIdV1>, BackendDispatchError> {
    let Some(agent) = store.agent(agent_id).await.map_err(store_err)? else {
        return Ok(None);
    };
    let Some(ws) = store
        .workspace(&agent.workspace_id)
        .await
        .map_err(store_err)?
    else {
        return Ok(None);
    };
    Ok(Some(ws.project_id))
}

pub(crate) async fn project_id_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Option<ProjectIdV1>, BackendDispatchError> {
    project_id_for_agent_in(&state.store, agent_id).await
}

async fn effective_set_for_agent_projects(
    home: &Path,
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
) -> Result<(EffectiveAccountSetV1, BTreeSet<ProjectIdV1>), BackendDispatchError> {
    effective_set_for_agent_projects_within(home, store, agent_id, MAX_ANCESTOR_HOPS).await
}

async fn effective_set_for_agent_projects_within(
    home: &Path,
    store: &SqliteDomainStore,
    agent_id: &AgentIdV1,
    max_hops: usize,
) -> Result<(EffectiveAccountSetV1, BTreeSet<ProjectIdV1>), BackendDispatchError> {
    if !any_records_exist(home)? {
        return Ok((EffectiveAccountSetV1::Unrestricted, BTreeSet::new()));
    }
    let mut set = EffectiveAccountSetV1::Unrestricted;
    let mut working_project = None;
    let mut visited = BTreeSet::new();
    let mut seen_projects = BTreeSet::new();
    let mut current = Some(agent_id.clone());
    let mut hops = 0usize;
    while let Some(id) = current.take() {
        if !visited.insert(id.clone()) {
            break;
        }
        if hops > max_hops {
            return Err(
                BackendDispatchError::terminal("agent_manager_chain_too_long").with_message(
                    &format!(
                        "Cannot verify allowed accounts: the parent agent chain exceeds \
                         {MAX_ANCESTOR_HOPS} links."
                    ),
                ),
            );
        }
        hops += 1;
        let workspace_project = project_id_for_agent_in(store, &id).await?;
        if &id == agent_id {
            working_project = workspace_project.clone();
        }
        if let Some(project_id) = &workspace_project
            && seen_projects.insert(project_id.clone())
        {
            let record = read_record_for_project_in(home, project_id)?;
            set = set.intersect(EffectiveAccountSetV1::from_record(record));
        }
        if let Some(receipt) = store
            .agent_spawn_receipt_by_agent_id(&id)
            .await
            .map_err(store_err)?
        {
            if &id == agent_id && working_project.is_none() {
                working_project = Some(receipt.plan.request.project_id.clone());
            }
            if workspace_project.is_none()
                && seen_projects.insert(receipt.plan.request.project_id.clone())
            {
                let record = read_record_for_project_in(home, &receipt.plan.request.project_id)?;
                set = set.intersect(EffectiveAccountSetV1::from_record(record));
            }
            current = if let Some(parent_agent) = receipt.plan.request.parent_agent {
                Some(parent_agent.agent_id)
            } else if let Some(parent_session) = receipt.plan.request.parent {
                crate::agent_spawn_parents::session_agent(store, &parent_session)
                    .await
                    .map_err(BackendDispatchError::from)?
            } else {
                None
            };
        }
    }
    Ok((
        with_keeps(home, working_project.as_ref(), set)?,
        seen_projects,
    ))
}

pub(crate) async fn effective_set_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<EffectiveAccountSetV1, BackendDispatchError> {
    Ok(
        effective_set_for_agent_projects(&state.home, &state.store, agent_id)
            .await?
            .0,
    )
}

pub(crate) async fn effective_set_for_start_optional_project(
    state: &ServiceState,
    project_id: Option<&ProjectIdV1>,
    parent_agent: Option<&AgentSpawnParentAgentV1>,
    parent_session: Option<&AgentSpawnParentV1>,
) -> Result<StartAccountSet, BackendDispatchError> {
    if !any_records_exist(&state.home)? {
        return Ok(StartAccountSet::default());
    }
    let target_set = match project_id {
        Some(project_id) => effective_set_for_project(state, project_id)?,
        None => effective_set_in(&state.home, None)?,
    };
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
        return Ok(StartAccountSet {
            set: target_set,
            cross_project_helper: false,
        });
    };
    let (parent_set, parent_projects) = effective_set_for_agent_projects_within(
        &state.home,
        &state.store,
        &parent_id,
        MAX_ANCESTOR_HOPS.saturating_sub(1),
    )
    .await?;
    let cross_project_helper = parent_set.is_restricted()
        && project_id.is_none_or(|pid| parent_projects.iter().any(|p| p != pid));
    Ok(StartAccountSet {
        set: parent_set.intersect(target_set),
        cross_project_helper,
    })
}

pub(crate) async fn effective_set_for_start(
    state: &ServiceState,
    project_id: &ProjectIdV1,
    parent_agent: Option<&AgentSpawnParentAgentV1>,
    parent_session: Option<&AgentSpawnParentV1>,
) -> Result<StartAccountSet, BackendDispatchError> {
    effective_set_for_start_optional_project(state, Some(project_id), parent_agent, parent_session)
        .await
}

async fn observe_identities_in(
    credential_profiles: &ProviderCredentialProfileRegistry<SqliteDomainStore>,
    provider_id: &ProviderIdV1,
    registered: &[ProviderCredentialProfileV1],
    extra: &[&AgentExecutionProfileV1],
    observed_at_ms: i64,
) -> ProviderRecoveryAccountIdentitiesV1 {
    if !provider_reports_account_identity(provider_id) {
        return ProviderRecoveryAccountIdentitiesV1::default();
    }
    let mut identities = credential_profiles
        .observe_all_provider_identities(provider_id, registered, observed_at_ms)
        .await;
    for login in extra {
        if identities.account_for_login(login, registered).is_some()
            || login.unclaimed_reference_id().is_some()
        {
            continue;
        }
        if let Some(obs) = credential_profiles
            .observe_profile_login(provider_id, login, observed_at_ms)
            .await
        {
            identities.insert_login(login, obs.group_identity.as_deref());
        }
    }
    identities
}

pub(crate) async fn observe_identities(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    registered: &[ProviderCredentialProfileV1],
    extra: &[&AgentExecutionProfileV1],
    observed_at_ms: i64,
) -> ProviderRecoveryAccountIdentitiesV1 {
    observe_identities_in(
        &state.credential_profiles,
        provider_id,
        registered,
        extra,
        observed_at_ms,
    )
    .await
}

pub(crate) async fn keep_error(
    state: &ServiceState,
    provider: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    reason: KeepRefusal<'_>,
) -> BackendDispatchError {
    let name = crate::agent_recovery::display_account_name(state, provider, login).await;
    match reason {
        KeepRefusal::Unreadable => BackendDispatchError::retry_same(
            PROJECT_ACCOUNTS_UNREADABLE_CODE_V1,
            &format!("Cannot read the projects {name} is kept for. Try again."),
        ),
        KeepRefusal::KeptFor(projects) => {
            let catalog = crate::projects_catalog(state).await.ok();
            // A project's ID says nothing to a person: only names go out.
            let names: Vec<_> = projects
                .iter()
                .filter_map(|id| catalog.as_ref()?.project(id.as_str()))
                .map(|p| p.projection().display_name.clone())
                .collect();
            if names.is_empty() {
                return BackendDispatchError::terminal(PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1)
                    .with_message(&format!("Dure can't name the projects that keep {name}."));
            }
            BackendDispatchError::terminal(PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1)
                .with_message(&format!("{name} is kept for {}.", names.join(", ")))
                .with_details(json!({"account":name,"keptFor":names}))
        }
    }
}

pub(crate) async fn check_account_start(
    state: &ServiceState,
    set: &EffectiveAccountSetV1,
    provider_id: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    observed_at_ms: i64,
    cross_project_helper: bool,
) -> Result<(), BackendDispatchError> {
    if !set.needs_check() {
        return Ok(());
    }
    let registered = state
        .store
        .provider_credential_profiles(provider_id)
        .await
        .map_err(|error| {
            BackendDispatchError::retry_same(
                "provider_credential_profile_store_failed",
                &format!("Could not read registered accounts to check this project's account set: {error}"),
            )
        })?;
    let identities =
        observe_identities(state, provider_id, &registered, &[login], observed_at_ms).await;
    if let Some(reason) = set.keep_refusal(provider_id, login, &registered, &identities) {
        return Err(keep_error(state, provider_id, login, reason).await);
    }
    match decide_account_start(set, provider_id, login, &registered, &identities) {
        ProjectAccountDecisionV1::Allowed => Ok(()),
        ProjectAccountDecisionV1::OutsideProjectSet => {
            Err(not_allowed_for_set(set, cross_project_helper))
        }
    }
}

/// `switching` is false where the Agent goes on with the account it has: a
/// keep never refuses that, a project's set does.
pub(crate) async fn check_agent_account_switch(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    provider_id: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    switching: bool,
) -> Result<(), BackendDispatchError> {
    let mut set = effective_set_for_agent(state, agent_id).await?;
    if !switching {
        set = set.without_keeps();
    }
    if !set.needs_check() {
        return Ok(());
    }
    let now = now_ms().map_err(|_| "agent_runtime_clock_unavailable")?;
    check_account_start(state, &set, provider_id, login, now, false).await
}

#[must_use]
pub(crate) fn attempt_permitted_by(
    attempt: &dure_app::AgentRecoveryAttemptV1,
    policy: &ProviderRecoveryPolicyV1,
    project_set: &EffectiveAccountSetV1,
) -> bool {
    if !attempt.permitted_by(policy) {
        return false;
    }
    if project_set.needs_check()
        && let Some(target) = attempt.target()
        && target.profile.provider_id != policy.provider_id
    {
        return policy
            .goes_on_with(attempt.source_interaction_profile())
            .iter()
            .any(|a| a.profile == target.profile);
    }
    true
}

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
    if !set.needs_check() {
        return base_hold;
    }
    if !set.is_restricted() && base_hold.is_some() {
        return base_hold;
    }
    let policy = effective_policy.filter(|p| p.enabled)?;
    let source = attempt.source_login();
    let has_other = policy.accounts.iter().any(|a| !a.profile.is_login(&source))
        || !policy
            .goes_on_with(attempt.source_interaction_profile())
            .is_empty();
    if !set.is_restricted() {
        return if !has_other && held_keep(state, attempt, observed_at_ms).await.is_some() {
            Some(dure_app::AgentRecoveryHoldV1::ProjectAccounts)
        } else {
            base_hold
        };
    }
    if !has_other || !attempt.other_organization_targets().is_empty() {
        Some(dure_app::AgentRecoveryHoldV1::ProjectAccounts)
    } else {
        None
    }
}

/// Explain a held move from the same policy and identities used for selection.
pub(crate) async fn held_keep(
    state: &ServiceState,
    attempt: &dure_app::AgentRecoveryAttemptV1,
    now: i64,
) -> Option<BackendDispatchError> {
    let set = effective_set_for_agent(state, attempt.agent_id())
        .await
        .ok()?;
    if !matches!(set, EffectiveAccountSetV1::WithKeeps { .. }) {
        return None;
    }
    let provider = attempt.provider_id();
    let global = state
        .store
        .provider_recovery_policy(provider)
        .await
        .ok()??;
    let mut candidates = global.accounts.clone();
    if set.is_restricted() {
        let allowed = EffectiveAccountSetV1::Restricted(set.restrictions()?.to_vec());
        candidates = build_effective_policy(state, &allowed, &global, now)
            .await
            .ok()?
            .accounts;
    }
    candidates.extend(
        state
            .store
            .go_on_accounts(&global, attempt.source_interaction_profile())
            .await
            .ok()?
            .into_iter()
            .flatten(),
    );
    for account in candidates {
        let (provider, login) = (&account.profile.provider_id, account.execution_profile());
        if provider == attempt.provider_id() && account.profile.is_login(&attempt.source_login()) {
            continue;
        }
        let Ok(registered) = state.store.provider_credential_profiles(provider).await else {
            continue;
        };
        let identities = observe_identities(state, provider, &registered, &[&login], now).await;
        if let Some(reason) = set.keep_refusal(provider, &login, &registered, &identities) {
            return Some(keep_error(state, provider, &login, reason).await);
        }
    }
    None
}

/// Single owner for signed-out automatic switches across `provider_recovery_api`,
/// `phone_hub/recovery`, and `phone_hub/watch`. Respects both narrowing/empty/unreadable
/// project sets AND unlisted-globally accounts allowed by a project's set.
pub(crate) async fn signed_out_switches(
    state: &ServiceState,
    observed_at_ms: i64,
    identities: &HashMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
) -> Result<Vec<AgentSignedOutSwitchV1>, DomainStoreErrorV1> {
    signed_out_switches_on(
        &state.home,
        &state.store,
        &state.credential_profiles,
        observed_at_ms,
        identities,
    )
    .await
}

pub(crate) async fn signed_out_switches_on(
    home: &Path,
    store: &SqliteDomainStore,
    credential_profiles: &ProviderCredentialProfileRegistry<SqliteDomainStore>,
    observed_at_ms: i64,
    identities: &HashMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
) -> Result<Vec<AgentSignedOutSwitchV1>, DomainStoreErrorV1> {
    let mut policies = SignedOutSwitchPoliciesV1::default();
    match any_records_exist(home) {
        Ok(false) => {
            return store
                .agent_signed_out_switches_with(observed_at_ms, identities)
                .await;
        }
        Err(_) => {
            policies.block_all = true;
            return store
                .agent_signed_out_switches_with_policies(observed_at_ms, identities, &policies)
                .await;
        }
        Ok(true) => {}
    }
    let candidates = store.open_native_recovery_agents(observed_at_ms).await?;
    for (agent_id, provider_id) in candidates {
        match effective_recovery_policy_for_agent_in(
            home,
            store,
            credential_profiles,
            &agent_id,
            &provider_id,
            observed_at_ms,
        )
        .await
        {
            Ok((set, Some(effective))) if set.needs_check() => {
                if !set.is_restricted() {
                    policies.filtered_agents.insert(agent_id.clone());
                }
                policies.overrides.insert(agent_id, effective);
            }
            Ok((set, None)) if set.needs_check() => {
                policies.blocked_agents.insert(agent_id);
            }
            Ok(_) => {}
            Err(_) => {
                policies.blocked_agents.insert(agent_id);
            }
        }
    }
    store
        .agent_signed_out_switches_with_policies(observed_at_ms, identities, &policies)
        .await
}

async fn effective_recovery_policy_for_agent_in(
    home: &Path,
    store: &SqliteDomainStore,
    credential_profiles: &ProviderCredentialProfileRegistry<SqliteDomainStore>,
    agent_id: &AgentIdV1,
    provider_id: &ProviderIdV1,
    observed_at_ms: i64,
) -> Result<(EffectiveAccountSetV1, Option<ProviderRecoveryPolicyV1>), BackendDispatchError> {
    let (set, _) = effective_set_for_agent_projects(home, store, agent_id).await?;
    if !set.needs_check() {
        return Ok((set, None));
    }
    let Some(global_policy) = store
        .provider_recovery_policy(provider_id)
        .await
        .map_err(store_err)?
    else {
        return Ok((set, None));
    };
    let effective = build_effective_policy_in(
        store,
        credential_profiles,
        &set,
        &global_policy,
        observed_at_ms,
    )
    .await?;
    Ok((set, Some(effective)))
}

pub(crate) async fn effective_recovery_policy_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    provider_id: &ProviderIdV1,
    observed_at_ms: i64,
) -> Result<(EffectiveAccountSetV1, Option<ProviderRecoveryPolicyV1>), BackendDispatchError> {
    effective_recovery_policy_for_agent_in(
        &state.home,
        &state.store,
        &state.credential_profiles,
        agent_id,
        provider_id,
        observed_at_ms,
    )
    .await
}

async fn build_effective_policy_in(
    store: &SqliteDomainStore,
    credential_profiles: &ProviderCredentialProfileRegistry<SqliteDomainStore>,
    set: &EffectiveAccountSetV1,
    global_policy: &ProviderRecoveryPolicyV1,
    observed_at_ms: i64,
) -> Result<ProviderRecoveryPolicyV1, BackendDispatchError> {
    if !set.needs_check() {
        return Ok(global_policy.clone());
    }
    let provider_id = &global_policy.provider_id;
    let registered = store
        .provider_credential_profiles(provider_id)
        .await
        .map_err(store_err)?;
    let names = store
        .provider_account_names(provider_id)
        .await
        .map_err(store_err)?;
    let identities = observe_identities_in(
        credential_profiles,
        provider_id,
        &registered,
        &[],
        observed_at_ms,
    )
    .await;
    let other_providers: BTreeSet<ProviderIdV1> = global_policy
        .go_on_with
        .iter()
        .chain(&global_policy.terminals_go_on_with)
        .filter(|a| a.profile.provider_id != *provider_id)
        .map(|a| a.profile.provider_id.clone())
        .collect();
    let mut other_data = Vec::with_capacity(other_providers.len());
    for other in other_providers {
        let reg = store
            .provider_credential_profiles(&other)
            .await
            .map_err(store_err)?;
        let n = store
            .provider_account_names(&other)
            .await
            .map_err(store_err)?;
        let ids =
            observe_identities_in(credential_profiles, &other, &reg, &[], observed_at_ms).await;
        other_data.push((other, reg, n, ids));
    }
    let go_on_inputs: Vec<GoOnProviderInputsV1<'_>> = other_data
        .iter()
        .map(
            |(provider_id, registered, names, identities)| GoOnProviderInputsV1 {
                provider_id,
                registered,
                names,
                identities,
            },
        )
        .collect();
    // Expand provider choices before filtering so a later expansion cannot
    // reintroduce a kept login. Only a project set can replace the list.
    let mut expanded;
    let global_policy = if set.is_restricted() {
        global_policy
    } else {
        expanded = global_policy.clone();
        expanded.go_on_with = store
            .go_on_accounts(
                global_policy,
                dure_app::AgentInteractionProfileV1::StructuredProtocol,
            )
            .await
            .map_err(store_err)?
            .into_iter()
            .flatten()
            .collect();
        expanded.terminals_go_on_with = store
            .go_on_accounts(
                global_policy,
                dure_app::AgentInteractionProfileV1::NativeCli,
            )
            .await
            .map_err(store_err)?
            .into_iter()
            .flatten()
            .collect();
        &expanded
    };
    Ok(effective_recovery_policy(
        set,
        global_policy,
        &registered,
        &names,
        &identities,
        &go_on_inputs,
    ))
}

pub(crate) async fn build_effective_policy(
    state: &ServiceState,
    set: &EffectiveAccountSetV1,
    global_policy: &ProviderRecoveryPolicyV1,
    observed_at_ms: i64,
) -> Result<ProviderRecoveryPolicyV1, BackendDispatchError> {
    build_effective_policy_in(
        &state.store,
        &state.credential_profiles,
        set,
        global_policy,
        observed_at_ms,
    )
    .await
}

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
        .map_err(store_err)?;
    let names = state
        .store
        .provider_account_names(provider_id)
        .await
        .map_err(store_err)?;
    let identities = observe_identities(state, provider_id, &registered, &[], observed_at_ms).await;
    let mut logins: Vec<_> = allowed_recovery_accounts(
        set,
        provider_id,
        preferred,
        &registered,
        &names,
        &identities,
    )
    .into_iter()
    .map(|a| (a.execution_profile(), Some(a)))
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
        let default_id = identities.account_of(PROVIDER_DEFAULT_ACCOUNT_ID_V1);
        let dup = default_id.is_some()
            && logins
                .iter()
                .any(|(login, _)| identities.account_for_login(login, &registered) == default_id);
        if !dup {
            logins.push((AgentExecutionProfileV1::ProviderDefault, None));
        }
    }
    Ok(logins)
}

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
    if !old_set.needs_check() && !new_set.needs_check() {
        return Ok(());
    }
    let mut providers = BTreeSet::from([current_provider.clone()]);
    for set in [&old_set, &new_set] {
        for entries in set.restrictions().unwrap_or(&[]) {
            providers.extend(entries.iter().map(|e| e.provider_id.clone()));
        }
    }
    let mut registered_by_provider = BTreeMap::new();
    let mut identities_by_provider = BTreeMap::new();
    for provider in providers {
        let reg = state
            .store
            .provider_credential_profiles(&provider)
            .await
            .map_err(store_err)?;
        let extra = if provider == *current_provider {
            vec![current_login]
        } else {
            Vec::new()
        };
        let ids = observe_identities(state, &provider, &reg, &extra, observed_at_ms).await;
        registered_by_provider.insert(provider.clone(), reg);
        identities_by_provider.insert(provider, ids);
    }
    if let Some(reason) = new_set.keep_refusal(
        current_provider,
        current_login,
        &registered_by_provider[current_provider],
        &identities_by_provider[current_provider],
    ) {
        return Err(keep_error(state, current_provider, current_login, reason).await);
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
            Err(
                BackendDispatchError::terminal(PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1).with_message(
                    &project_accounts_move_widens_message(source_project_id, target_project_id),
                ),
            )
        }
        ProjectMoveCheckV1::CurrentAccountNotAllowed => Err(BackendDispatchError::terminal(
            PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1,
        )
        .with_message(&project_accounts_move_current_not_allowed_message(
            target_project_id,
        ))),
    }
}

/// Enforces per-project account set rules when starting a new agent on an
/// existing provider conversation (`dure runs resume --conversation ID --new-agent`).
///
/// Where Dure's records name an agent for that conversation, applies the same
/// rule as [`check_project_move`] so a conversation cannot leave its project
/// for a wider account set or an account disallowed by the target project.
/// Where no record names the conversation, the start may go on.
pub(crate) async fn check_conversation_resume(
    state: &ServiceState,
    target_project_id: &ProjectIdV1,
    provider_id: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    provider_conversation_ref: Option<&str>,
    observed_at_ms: i64,
) -> Result<(), BackendDispatchError> {
    let Some(conversation) = provider_conversation_ref else {
        return Ok(());
    };
    if !any_records_exist(&state.home)? {
        return Ok(());
    }
    let holders = state
        .store
        .agents_recorded_on_conversation(provider_id, conversation)
        .await
        .map_err(store_err)?;
    for holder_id in holders {
        let source_project_id = match project_id_for_agent_in(&state.store, &holder_id).await? {
            Some(project_id) => project_id,
            None => match state
                .store
                .agent_spawn_receipt_by_agent_id(&holder_id)
                .await
                .map_err(store_err)?
            {
                Some(receipt) => receipt.plan.request.project_id,
                None => continue,
            },
        };
        check_project_move(
            state,
            &holder_id,
            &source_project_id,
            target_project_id,
            provider_id,
            login,
            observed_at_ms,
        )
        .await?;
    }
    Ok(())
}

async fn outside_agents(
    state: &ServiceState,
    project_id: &ProjectIdV1,
    set: &EffectiveAccountSetV1,
    observed_at_ms: i64,
) -> Result<Vec<Value>, BackendDispatchError> {
    if !set.needs_check() {
        return Ok(Vec::new());
    }
    let selections = state
        .store
        .open_project_agent_selections(project_id)
        .await
        .map_err(store_err)?;
    let mut cache = BTreeMap::new();
    let mut outside = Vec::new();
    for (display_name, sel) in selections {
        if !cache.contains_key(&sel.provider_id) {
            let reg = state
                .store
                .provider_credential_profiles(&sel.provider_id)
                .await
                .map_err(store_err)?;
            let ids = observe_identities(state, &sel.provider_id, &reg, &[], observed_at_ms).await;
            cache.insert(sel.provider_id.clone(), (reg, ids));
        }
        let (reg, ids) = &cache[&sel.provider_id];
        if !decide_account_start(set, &sel.provider_id, &sel.execution_profile, reg, ids)
            .is_allowed()
        {
            outside.push(json!({
                "agentId": sel.agent_id,
                "displayName": display_name,
                "providerId": sel.provider_id,
                "accountId": sel.execution_profile.reference_id().unwrap_or(PROVIDER_DEFAULT_ACCOUNT_ID_V1),
            }));
        }
    }
    Ok(outside)
}

pub(crate) async fn get(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let GetBody { project_id, .. } = parse(body, |b: &GetBody| b.schema_version)?;
    let record = read_record_for_project(state, &project_id)?;
    let set = with_keeps(
        &state.home,
        Some(&project_id),
        EffectiveAccountSetV1::from_record(record.clone()),
    )?;
    let outside = outside_agents(state, &project_id, &set, now_ms().unwrap_or(0)).await?;
    let mut response = json!({
        "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        "projectId": project_id,
        "restricted": record.is_some(),
        "accounts": record.as_ref().map(|r| r.accounts.as_slice()).unwrap_or(&[]),
        "outsideAgents": outside,
    });
    if let Some(record) = &record {
        response["updatedAtMs"] = json!(record.updated_at_ms);
    }
    if matches!(set, EffectiveAccountSetV1::WithKeeps { .. }) {
        // One observation per provider for both the project editor and the phone.
        // The phone's outside-set confirmation cannot authorize a keep.
        let mut kept_logins = Vec::new();
        let mut kept_entries = Vec::new();
        let now = now_ms().unwrap_or_default();
        let entries = record.as_ref().map_or(&[][..], |r| r.accounts.as_slice());
        let providers: BTreeSet<_> = state
            .agent_providers
            .provider_ids()
            .chain(entries.iter().map(|entry| &entry.provider_id))
            .collect();
        for provider in providers {
            let registered = state
                .store
                .provider_credential_profiles(provider)
                .await
                .map_err(store_err)?;
            let ids = observe_identities(state, provider, &registered, &[], now).await;
            let mut logins: BTreeMap<_, _> = registered
                .iter()
                .map(|p| (p.reference_id.as_str(), p.execution_profile()))
                .collect();
            logins.insert(
                PROVIDER_DEFAULT_ACCOUNT_ID_V1,
                AgentExecutionProfileV1::ProviderDefault,
            );
            // An account the backend hasn't registered yet can be kept too.
            if let EffectiveAccountSetV1::WithKeeps { excluded, .. } = &set {
                for keep in excluded
                    .iter()
                    .filter(|r| &r.account.provider_id == provider)
                {
                    let id = keep.account.account_id.as_str();
                    logins.entry(id).or_insert_with(|| {
                        AgentExecutionProfileV1::CredentialReference {
                            reference_id: id.to_owned(),
                            credential_generation: None,
                        }
                    });
                }
            }
            for (&id, login) in &logins {
                if set
                    .keep_refusal(provider, login, &registered, &ids)
                    .is_some()
                {
                    kept_logins.push(json!({"providerId":provider,"accountId":id}));
                }
            }
            for entry in entries.iter().filter(|e| &e.provider_id == provider) {
                let removed = AgentExecutionProfileV1::CredentialReference {
                    reference_id: entry.account_id.clone(),
                    credential_generation: None,
                };
                let login = logins.get(entry.account_id.as_str()).unwrap_or(&removed);
                if let Some(reason) = set.keep_refusal(provider, login, &registered, &ids) {
                    let projects = match reason {
                        KeepRefusal::KeptFor(p) => p,
                        KeepRefusal::Unreadable => &[],
                    };
                    kept_entries.push(json!({
                        "providerId":provider,"accountId":entry.account_id,"keptFor":projects
                    }));
                }
            }
        }
        if !kept_logins.is_empty() {
            response["keptLogins"] = json!(kept_logins);
        }
        if !kept_entries.is_empty() {
            response["keptAccounts"] = json!(kept_entries);
        }
    }
    Ok(response)
}

pub(crate) async fn list(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let ListBody { .. } = parse(body, |b: &ListBody| b.schema_version)?;
    let (records, unreadable) = list_project_accounts(&state.home).map_err(|error| {
        BackendDispatchError::retry_same(PROJECT_ACCOUNTS_UNREADABLE_CODE_V1, &error.to_string())
    })?;
    let projects: Vec<Value> = records
        .into_iter()
        .map(|r| json!({"projectId": r.project_id, "restricted": true, "accounts": r.accounts, "updatedAtMs": r.updated_at_ms}))
        .collect();
    let unreadable: Vec<Value> = unreadable
        .into_iter()
        .map(|e| json!({"fileName": e.file_name, "error": e.error}))
        .collect();
    Ok(json!({
        "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        "projects": projects,
        "unreadable": unreadable,
    }))
}

pub(crate) async fn set(state: &ServiceState, body: &Value) -> Result<Value, BackendDispatchError> {
    let SetBody {
        project_id,
        accounts,
        signed,
        ..
    } = parse(body, |b: &SetBody| b.schema_version)?;
    if accounts.len() > MAX_PROJECT_ALLOWED_ACCOUNTS_V1 {
        return Err(INVALID.into());
    }
    for account in &accounts {
        account.validate().map_err(|_| INVALID.to_string())?;
    }
    let signed_accounts: Vec<SignedProjectAccount<'_>> = accounts
        .iter()
        .map(|a| SignedProjectAccount {
            provider_id: a.provider_id.as_str(),
            account_id: a.account_id.as_str(),
            provider_identity: a.provider_identity.as_deref(),
        })
        .collect();
    let bytes = project_accounts_set_bytes(
        &state.scope_id,
        project_id.as_str(),
        &signed_accounts,
        signed.at_ms,
    );
    let _one = state.folder_questions.signed.lock().await;
    let answer = verify_signed_app(&state.home, &signed, &bytes, &SIGNED_CODES, not_written_msg)?;
    let updated_at_ms = i64::try_from(signed.at_ms).map_err(|_| INVALID.to_string())?;
    let mut record = ProjectAllowedAccountsRecordV1 {
        schema_version: PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        project_id: project_id.clone(),
        accounts,
        updated_at_ms,
    };
    record.validate().map_err(|_| INVALID.to_string())?;
    record.normalize();
    answer.count(&signed, not_written_msg)?;
    write_project_accounts(&state.home, &record).map_err(|error| match error {
        ProjectAccountsStorageErrorV1::Invalid(msg) => {
            BackendDispatchError::terminal(INVALID).with_message(&msg)
        }
        other => not_written_msg(other.to_string()),
    })?;
    crate::agent_recovery::other_reset::settings_changed(state);
    let set = with_keeps(
        &state.home,
        Some(&project_id),
        EffectiveAccountSetV1::from_record(Some(record.clone())),
    );
    let mut response = json!({
        "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        "projectId": record.project_id,
        "restricted": true,
        "accounts": record.accounts,
        "updatedAtMs": record.updated_at_ms,
    });
    // The set is already written and in force; if reading open agents fails,
    // still return the written set and omit `outsideAgents`.
    if let Ok(set) = set
        && let Ok(outside) =
            outside_agents(state, &project_id, &set, now_ms().unwrap_or(updated_at_ms)).await
    {
        response["outsideAgents"] = json!(outside);
    }
    Ok(response)
}

pub(crate) async fn clear(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let ClearBody {
        project_id, signed, ..
    } = parse(body, |b: &ClearBody| b.schema_version)?;
    let bytes = project_accounts_clear_bytes(&state.scope_id, project_id.as_str(), signed.at_ms);
    let _one = state.folder_questions.signed.lock().await;
    let answer = verify_signed_app(&state.home, &signed, &bytes, &SIGNED_CODES, not_written_msg)?;
    answer.count(&signed, not_written_msg)?;
    let cleared = clear_project_accounts(&state.home, &project_id)
        .map_err(|e| not_written_msg(e.to_string()))?;
    crate::agent_recovery::other_reset::settings_changed(state);
    Ok(json!({
        "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        "projectId": project_id,
        "restricted": false,
        "cleared": cleared,
    }))
}

/// Puts a project called `id` into the catalog, so a keep can name it.
#[cfg(test)]
pub(crate) fn name_project(state: &ServiceState, id: &str) {
    let folder = state.projects_catalog_path.parent().unwrap().join(id);
    std::fs::create_dir_all(&folder).unwrap();
    let root = dunce::canonicalize(&folder).unwrap();
    crate::project_catalog::register_project(
        &state.projects_catalog_path,
        id.into(),
        id.into(),
        root.to_str().unwrap().into(),
    )
    .unwrap();
}

#[cfg(test)]
pub(crate) fn keep_for(home: &Path, provider: &str, id: &str, project: &str) -> std::path::PathBuf {
    use sha2::{Digest as _, Sha256};
    let dir = home.join("account-keeps");
    dure_private_files::create_private_folders(&dir).unwrap();
    let hash = Sha256::digest(format!("{provider}\0{id}"));
    let path = dir.join(format!("{hash:x}.json"));
    crate::private_record::write(
        &path,
        &json!({
            "schemaVersion":1, "account":{"providerId":provider,"accountId":id},
            "projectIds":[project], "updatedAtMs":1
        }),
    )
    .unwrap();
    path
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct KeepBody {
    schema_version: u16,
    account: ProjectAllowedAccountV1,
    project_ids: Vec<ProjectIdV1>,
    signed: SignedAppProof,
}

pub(crate) async fn set_keep(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let KeepBody {
        schema_version,
        account,
        project_ids,
        signed,
    } = parse(body, |b: &KeepBody| b.schema_version)?;
    let record = AccountKeepRecordV1 {
        schema_version,
        account,
        project_ids,
        updated_at_ms: i64::try_from(signed.at_ms).map_err(|_| INVALID.to_owned())?,
    };
    record.validate().map_err(|_| INVALID.to_owned())?;
    let slot = SignedProjectAccount {
        provider_id: record.account.provider_id.as_str(),
        account_id: &record.account.account_id,
        provider_identity: record.account.provider_identity.as_deref(),
    };
    let projects: Vec<_> = record.project_ids.iter().map(ProjectIdV1::as_str).collect();
    let bytes = dure_phone_hub::signed_answers::account_keep_bytes(
        &state.scope_id,
        slot,
        &projects,
        signed.at_ms,
    );
    let _one = state.folder_questions.signed.lock().await;
    let answer = verify_signed_app(
        &state.home,
        &signed,
        &bytes,
        &KEEP_SIGNED_CODES,
        not_written_msg,
    )?;
    answer.count(&signed, not_written_msg)?;
    write_account_keep(&state.home, &record).map_err(|e| not_written_msg(e.to_string()))?;
    crate::agent_recovery::other_reset::settings_changed(state);
    Ok(json!({"schemaVersion":1}))
}

pub(crate) fn keeps_for_provider(
    home: &Path,
    provider: &ProviderIdV1,
) -> Result<Vec<Value>, BackendDispatchError> {
    let (records, _) = list_account_keeps(home).map_err(unreadable_keeps)?;
    Ok(records
        .into_iter()
        .filter(|r| r.account.provider_id == *provider)
        .map(|r| json!({"accountId":r.account.account_id,"projectIds":r.project_ids}))
        .collect())
}

pub(crate) async fn list_keeps(
    state: &ServiceState,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    let _: ListBody = parse(body, |b: &ListBody| b.schema_version)?;
    let (records, damaged) = list_account_keeps(&state.home).map_err(unreadable_keeps)?;
    let now = now_ms().unwrap_or_default();
    // Use the same observed identities for side effects in the editor: another
    // slot signed into this account is affected too.
    let mut observed = BTreeMap::new();
    for provider in state.agent_providers.provider_ids() {
        let reg = state
            .store
            .provider_credential_profiles(provider)
            .await
            .map_err(store_err)?;
        let ids = observe_identities(state, provider, &reg, &[], now).await;
        observed.insert(provider.clone(), (reg, ids));
    }
    // A damaged record can't say whose it is, but its file is named for it.
    let unreadable: Vec<_> = damaged
        .into_iter()
        .map(|entry| {
            let account = observed.iter().find_map(|(provider, (registered, _))| {
                std::iter::once(PROVIDER_DEFAULT_ACCOUNT_ID_V1)
                    .chain(registered.iter().map(|p| p.reference_id.as_str()))
                    .find(|id| dure_app::account_keep_filename(provider, id) == entry.file_name)
                    .map(|id| json!({"providerId":provider,"accountId":id}))
            });
            let mut value = json!({"fileName":entry.file_name,"error":entry.error});
            if let Some(account) = account {
                value["account"] = account;
            }
            value
        })
        .collect();
    let usage = |project: &ProjectIdV1,
                 name: &str,
                 provider: &ProviderIdV1,
                 login: &AgentExecutionProfileV1| {
        let id = login
            .reference_id()
            .unwrap_or(PROVIDER_DEFAULT_ACCOUNT_ID_V1);
        let identity = observed
            .get(provider)
            .and_then(|(reg, ids)| ids.account_for_login(login, reg));
        json!({"projectId":project,"name":name,"providerId":provider,"accountId":id,"providerIdentity":identity})
    };
    let mut schedules = Vec::new();
    let mut agents = Vec::new();
    for schedule in state.store.enabled_schedules().await.map_err(store_err)? {
        if let Some(t) = schedule.target.run_template() {
            schedules.push(usage(
                &t.project_id,
                &schedule.name,
                &t.provider_id,
                &t.execution_profile,
            ));
        }
    }
    let projects: BTreeSet<_> = state
        .store
        .workspace_resolution_snapshot()
        .await
        .map_err(store_err)?
        .into_iter()
        .map(|w| w.project_id)
        .collect();
    for project in projects {
        for (name, sel) in state
            .store
            .open_project_agent_selections(&project)
            .await
            .map_err(store_err)?
        {
            agents.push(usage(
                &project,
                &name,
                &sel.provider_id,
                &sel.execution_profile,
            ));
        }
    }
    Ok(
        json!({"schemaVersion":1,"records":records,"unreadable":unreadable,"agents":agents,"schedules":schedules}),
    )
}
