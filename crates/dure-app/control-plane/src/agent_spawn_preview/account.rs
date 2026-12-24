//! Account choice is a preview input. Only the chosen, generation-pinned
//! execution profile belongs in the plan, exactly as for an explicit pick.
use dure_app::{
    AgentExecutionProfileV1, AgentSpawnJournalReceiptV1, AgentSpawnPreviewIntentV1,
    ProviderRecoveryStore,
};
use serde::{Deserialize, Serialize};

use crate::ServiceState;

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Choice {
    AppSelected,
    Fixed,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Notice {
    Limit,
    Planned,
}

pub(super) async fn choose(
    state: &ServiceState,
    request: &mut AgentSpawnPreviewIntentV1,
    choice: Choice,
    existing: Option<&AgentSpawnJournalReceiptV1>,
) -> Option<Notice> {
    let source = &request.execution_profile;
    if let Some(receipt) = existing {
        let planned = &receipt.plan.request;
        if choice == Choice::AppSelected
            && planned.provider_id == request.provider_id
            && planned.execution_profile != *source
            && matches!(
                planned.execution_profile,
                AgentExecutionProfileV1::CredentialReference {
                    credential_generation: Some(_),
                    ..
                }
            )
        {
            request.execution_profile = planned.execution_profile.clone();
            return Some(Notice::Planned);
        }
        return None;
    }
    let now = crate::now_ms().ok()?;
    let model = request.model.as_ref().map(|selection| selection.as_str());
    let login = state
        .credential_profiles
        .observe_profile_login(&request.provider_id, source, now)
        .await?;
    let window = login.launch_window(model)?;
    if window.used_percent < 100.0 || window.resets_at_ms.is_none_or(|reset| reset <= now) {
        return None;
    }
    if choice == Choice::AppSelected && login.signed_in != Some(false) {
        // Leave room for preview's own login check. Failure to establish
        // another login is never a reason to refuse the chosen one.
        if let Ok(Some(profile)) = tokio::time::timeout(
            std::time::Duration::from_millis(650),
            alternative(state, request, model, now),
        )
        .await
        {
            request.execution_profile = profile;
        }
    }
    Some(Notice::Limit)
}

async fn alternative(
    state: &ServiceState,
    request: &AgentSpawnPreviewIntentV1,
    model: Option<&str>,
    now: i64,
) -> Option<AgentExecutionProfileV1> {
    let provider = &request.provider_id;
    let source = &request.execution_profile;
    let policy = state
        .store
        .provider_recovery_policy(provider)
        .await
        .ok()??;
    if !policy.enabled || !policy.shares(source) {
        return None;
    }
    let mut pool = state
        .credential_profiles
        .observe_recovery_pool(provider, source, model, &policy, now)
        .await;
    let excluded = &mut pool.set_aside.unusable;
    excluded.extend(pool.set_aside.other_organization);
    while let Some(account) = state
        .store
        .best_launch_account(&policy, source, excluded, &pool.launch_usage, now)
        .await
        .ok()?
    {
        let observed = state
            .credential_profiles
            .observe_registered_logins(provider, std::slice::from_ref(&account.profile), None, now)
            .await;
        if observed
            .first()
            .is_some_and(|login| login.signed_in == Some(true))
        {
            return Some(account.execution_profile());
        }
        excluded.push(account.profile);
    }
    None
}
