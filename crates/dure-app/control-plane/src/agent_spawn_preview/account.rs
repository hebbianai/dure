//! Account choice is a preview input. Only the chosen, generation-pinned
//! execution profile belongs in the plan, exactly as for an explicit pick.
use dure_app::{
    AgentExecutionProfileV1, AgentSpawnJournalReceiptV1, AgentSpawnPreviewIntentV1,
    AgentSpawnWorktreePolicyV1, ProviderRecoveryStore,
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
#[serde(tag = "reason", rename_all = "snake_case")]
pub(super) enum Notice {
    Limit {
        limit: crate::provider_login_observation::LaunchLimit,
        #[serde(skip_serializing_if = "Option::is_none")]
        alternative: Option<String>,
    },
    Planned,
}

pub(super) async fn choose(
    state: &ServiceState,
    request: &mut AgentSpawnPreviewIntentV1,
    choice: Choice,
    existing: Option<&AgentSpawnJournalReceiptV1>,
    root: &std::path::Path,
) -> Option<Notice> {
    let source = &request.execution_profile;
    if let Some(receipt) = existing {
        let planned = &receipt.plan.request;
        if choice == Choice::AppSelected
            && planned.provider_id == request.provider_id
            && planned.execution_profile.reference_id() != source.reference_id()
            && !matches!(
                request.worktree,
                AgentSpawnWorktreePolicyV1::Cloud {
                    environment_id: Some(_)
                }
            )
            && match &planned.execution_profile {
                AgentExecutionProfileV1::CredentialReference {
                    credential_generation,
                    ..
                } => credential_generation.is_some(),
                // A registered source opts into v2 only on a cloud start.
                AgentExecutionProfileV1::ProviderDefault => {
                    matches!(request.worktree, AgentSpawnWorktreePolicyV1::Cloud { .. })
                }
            }
        {
            request.execution_profile = planned.execution_profile.clone();
            return Some(Notice::Planned);
        }
    }
    let now = crate::now_ms().ok()?;
    let model = request.model.as_ref().map(|selection| selection.as_str());
    let login = state
        .credential_profiles
        .observe_profile_login(&request.provider_id, source, now)
        .await?;
    let limit = login.launch_limit(model, now)?;
    if existing.is_none() && login.allows_alternative(source) {
        // Leave room for preview's own login check. Failure to establish
        // another login is never a reason to refuse the chosen one.
        if let Ok(Some(profile)) = tokio::time::timeout(
            std::time::Duration::from_millis(650),
            alternative(state, request, model, now, root),
        )
        .await
        {
            if choice == Choice::Fixed {
                return Some(Notice::Limit {
                    limit,
                    alternative: profile.reference_id().map(str::to_owned),
                });
            }
            request.execution_profile = profile;
        }
    }
    Some(Notice::Limit {
        limit,
        alternative: None,
    })
}

pub(crate) async fn alternative(
    state: &ServiceState,
    request: &AgentSpawnPreviewIntentV1,
    model: Option<&str>,
    now: i64,
    root: &std::path::Path,
) -> Option<AgentExecutionProfileV1> {
    let provider = &request.provider_id;
    let source = &request.execution_profile;
    // An environment ID belongs to the original login. The published
    // catalog cannot prove that another login's default serves this repo.
    // Only the checkout-based runtime verifies the repo in cloud preflight.
    if let AgentSpawnWorktreePolicyV1::Cloud { environment_id } = &request.worktree
        && (environment_id.is_some() || provider.as_str() != "claude")
    {
        return None;
    }
    candidate(
        state,
        provider,
        source,
        model,
        None,
        now,
        Some((request, root)),
    )
    .await
    .map(|account| account.execution_profile())
}

/// Launch and explicit moves use the same list, exclusions and ranking.
pub(crate) async fn candidate(
    state: &ServiceState,
    provider: &dure_app::ProviderIdV1,
    source: &AgentExecutionProfileV1,
    model: Option<&str>,
    matching: Option<crate::provider_login_observation::MoveWindow<'_>>,
    now: i64,
    launch: Option<(&AgentSpawnPreviewIntentV1, &std::path::Path)>,
) -> Option<dure_app::ProviderRecoveryAccountV1> {
    let cloud_root = launch.and_then(|(request, root)| {
        matches!(request.worktree, AgentSpawnWorktreePolicyV1::Cloud { .. }).then_some(root)
    });
    let policy = state
        .store
        .provider_recovery_policy(provider)
        .await
        .ok()??;
    if !policy.enabled || !policy.shares(source) {
        return None;
    }
    let mut pool = if matching.is_some() {
        // Offering a move must not reconcile or update the recovery journal.
        state
            .credential_profiles
            .observe_recovery_pool(source, model, matching, &policy, now)
            .await
    } else {
        crate::agent_recovery::observe_pool(state, &policy, source, model, now)
            .await
            .ok()?
    };
    let excluded = &mut pool.set_aside.unusable;
    excluded.extend(pool.set_aside.other_organization);
    while let Some(account) = state
        .store
        .best_launch_account(
            &policy,
            source,
            excluded,
            &pool.launch_usage,
            now,
            launch.map(|(request, _)| request),
        )
        .await
        .ok()?
    {
        let target = account.execution_profile();
        if let Some(root) = cloud_root {
            // Read the candidate's own trust before any launch preparation.
            // Preparing a profile synchronizes shared provider state.
            let credential = state
                .credential_profiles
                .resolve(provider, &target)
                .await
                .ok()??;
            if crate::claude_structured_runtime::cloud::trusted(root, Some(credential.directory()))
                .await
                .is_err()
            {
                excluded.push(account.profile);
                continue;
            }
        }
        let observed = state
            .credential_profiles
            .observe_registered_logins(provider, std::slice::from_ref(&account.profile), None, now)
            .await;
        let signed_in = match observed.first() {
            Some(login) if login.signed_in.is_some() => login.confirmed,
            // Some providers can only answer through the runtime's own
            // login check. An inconclusive answer never selects a login.
            Some(_) => state
                .structured_runtimes
                .resolve(provider)?
                .confirm_login(provider, &target, super::LOGIN_PROBE)
                .await
                .unwrap_or(false),
            None => false,
        };
        if signed_in
            && (matching.is_none()
                || state
                    .credential_profiles
                    .unshared(provider, [source, &target])
                    .await
                    .is_ok_and(|folders| folders.is_empty()))
            && state
                .credential_profiles
                .check_launch_links(provider, &target)
                .await
                .is_ok()
        {
            return Some(account);
        }
        excluded.push(account.profile);
    }
    None
}
