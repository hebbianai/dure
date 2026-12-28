//! Backend owner for per-project allowed account sets (#4643, #3734).
//!
//! Reads private per-project records via `dure_provider_profile::project_accounts`,
//! serves read-only operations (`get`, `list`) and signed remote writes (`set`,
//! `clear`), and funnels every account-picking and boundary site through the
//! pure decision owner in `dure_app::project_accounts`.

use std::collections::{BTreeMap, BTreeSet};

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
    decide_account_start, effective_recovery_policy,
    project_accounts_move_current_not_allowed_message, project_accounts_move_widens_message,
    project_accounts_not_allowed_message, project_accounts_unreadable_message,
    project_move_allowed_without_person, provider_reports_account_identity,
};
use dure_phone_hub::signed_answers::{
    SignedProjectAccount, project_accounts_clear_bytes, project_accounts_set_bytes,
};
use dure_provider_profile::{
    ProjectAccountsStorageErrorV1, clear_project_accounts, list_project_accounts,
    read_project_accounts, write_project_accounts,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::phone_hub::signed_answers::{SignedAppCodes, SignedAppProof, verify_signed_app};
use crate::{BackendDispatchError, ServiceState, now_ms};

pub(crate) const GET: &str = "project_accounts.get";
pub(crate) const LIST: &str = "project_accounts.list";
pub(crate) const SET: &str = "project_accounts.set";
pub(crate) const CLEAR: &str = "project_accounts.clear";

const MAX_ANCESTOR_HOPS: usize = 16;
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

pub(crate) fn read_record_for_project(
    state: &ServiceState,
    project_id: &ProjectIdV1,
) -> Result<Option<ProjectAllowedAccountsRecordV1>, BackendDispatchError> {
    read_project_accounts(&state.home, project_id).map_err(|error| {
        BackendDispatchError::retry_same(
            PROJECT_ACCOUNTS_UNREADABLE_CODE_V1,
            &project_accounts_unreadable_message(project_id, &error),
        )
    })
}

pub(crate) fn effective_set_for_project(
    state: &ServiceState,
    project_id: &ProjectIdV1,
) -> Result<EffectiveAccountSetV1, BackendDispatchError> {
    Ok(EffectiveAccountSetV1::from_record(read_record_for_project(
        state, project_id,
    )?))
}

pub(crate) async fn project_id_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<Option<ProjectIdV1>, BackendDispatchError> {
    let Some(agent) = state.store.agent(agent_id).await.map_err(store_err)? else {
        return Ok(None);
    };
    let Some(ws) = state
        .store
        .workspace(&agent.workspace_id)
        .await
        .map_err(store_err)?
    else {
        return Ok(None);
    };
    Ok(Some(ws.project_id))
}

pub(crate) async fn effective_set_for_agent(
    state: &ServiceState,
    agent_id: &AgentIdV1,
) -> Result<EffectiveAccountSetV1, BackendDispatchError> {
    let mut set = EffectiveAccountSetV1::Unrestricted;
    let mut visited = BTreeSet::new();
    let mut current = Some(agent_id.clone());
    for _ in 0..=MAX_ANCESTOR_HOPS {
        let Some(id) = current.take() else { break };
        if !visited.insert(id.clone()) {
            break;
        }
        let workspace_project = project_id_for_agent(state, &id).await?;
        if let Some(project_id) = &workspace_project {
            set = set.intersect(effective_set_for_project(state, project_id)?);
        }
        if let Some(receipt) = state
            .store
            .agent_spawn_receipt_by_agent_id(&id)
            .await
            .map_err(store_err)?
        {
            if workspace_project.is_none() {
                set = set.intersect(effective_set_for_project(
                    state,
                    &receipt.plan.request.project_id,
                )?);
            }
            current = if let Some(parent_agent) = receipt.plan.request.parent_agent {
                Some(parent_agent.agent_id)
            } else if let Some(parent_session) = receipt.plan.request.parent {
                crate::agent_spawn_parents::session_agent(&state.store, &parent_session)
                    .await
                    .map_err(BackendDispatchError::from)?
            } else {
                None
            };
        }
    }
    Ok(set)
}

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
    Ok(effective_set_for_agent(state, &parent_id)
        .await?
        .intersect(target_set))
}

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
                &format!("Could not read registered accounts to check this project's account set: {error}"),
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

pub(crate) async fn check_agent_account_switch(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    provider_id: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
) -> Result<(), BackendDispatchError> {
    let set = effective_set_for_agent(state, agent_id).await?;
    if !set.is_restricted() {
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
    if project_set.is_restricted()
        && let Some(target) = attempt.target()
        && target.profile.provider_id != policy.provider_id
    {
        return policy
            .go_on_with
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
    if !set.is_restricted() {
        return base_hold;
    }
    let policy = effective_policy.filter(|p| p.enabled)?;
    let source = attempt.source_login();
    let has_other = policy.accounts.iter().any(|a| !a.profile.is_login(&source))
        || !policy.go_on_with.is_empty();
    if !has_other || !attempt.other_organization_targets().is_empty() {
        Some(dure_app::AgentRecoveryHoldV1::ProjectAccounts)
    } else {
        None
    }
}

pub(crate) fn check_move_boundary(
    request: AccountMoveBoundaryRequestV1<'_>,
) -> AccountMoveBoundaryV1 {
    decide_account_move(request)
}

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
    let Some(global_policy) = state
        .store
        .provider_recovery_policy(provider_id)
        .await
        .map_err(store_err)?
    else {
        return Ok((set, None));
    };
    let effective = build_effective_policy(state, &set, &global_policy, observed_at_ms).await?;
    Ok((set, Some(effective)))
}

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
        .map_err(store_err)?;
    let names = state
        .store
        .provider_account_names(provider_id)
        .await
        .map_err(store_err)?;
    let identities = observe_identities(state, provider_id, &registered, &[], observed_at_ms).await;
    let other_providers: BTreeSet<ProviderIdV1> = global_policy
        .go_on_with
        .iter()
        .filter(|a| a.profile.provider_id != *provider_id)
        .map(|a| a.profile.provider_id.clone())
        .collect();
    let mut other_data = Vec::with_capacity(other_providers.len());
    for other in other_providers {
        let reg = state
            .store
            .provider_credential_profiles(&other)
            .await
            .map_err(store_err)?;
        let n = state
            .store
            .provider_account_names(&other)
            .await
            .map_err(store_err)?;
        let ids = observe_identities(state, &other, &reg, &[], observed_at_ms).await;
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
    Ok(effective_recovery_policy(
        set,
        global_policy,
        &registered,
        &names,
        &identities,
        &go_on_inputs,
    ))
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
    if !old_set.is_restricted() && !new_set.is_restricted() {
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
    let set = EffectiveAccountSetV1::from_record(record.clone());
    let outside = outside_agents(state, &project_id, &set, now_ms().unwrap_or(0)).await?;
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
    let set = EffectiveAccountSetV1::from_record(Some(record.clone()));
    let outside =
        outside_agents(state, &project_id, &set, now_ms().unwrap_or(updated_at_ms)).await?;
    Ok(json!({
        "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        "projectId": record.project_id,
        "restricted": true,
        "accounts": record.accounts,
        "updatedAtMs": record.updated_at_ms,
        "outsideAgents": outside,
    }))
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
    Ok(json!({
        "schemaVersion": PROJECT_ACCOUNTS_SCHEMA_VERSION_V1,
        "projectId": project_id,
        "restricted": false,
        "cleared": cleared,
    }))
}
