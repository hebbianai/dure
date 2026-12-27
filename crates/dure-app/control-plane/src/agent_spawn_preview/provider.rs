//! Opt-in provider selection belongs to New's locked planning step. Only
//! the resolved provider and generation-pinned login enter the spawn journal.
use dure_app::{
    AgentExecutionProfileV1, AgentProviderStructuredSessionRequestV1, AgentSpawnJournalReceiptV1,
    AgentSpawnPreviewIntentV1, AgentSpawnWorktreePolicyV1, ProviderCredentialProfileStore,
    ProviderIdV1, ProviderLaunchPermissionOverrideV1, ProviderLaunchRoomV1,
    ProviderRecoveryAccountV1, ProviderRecoveryStore,
};
use dure_provider_profile::login_usage::UsageWindowV1;
use serde_json::{Value, json};

use crate::provider_login_observation::ProviderLoginObservationV1;
use crate::{ServiceState, agent_spawn_api, provider_model_catalog};

const NO_ROOM: &str = "agent_spawn_no_provider_room";

pub(super) async fn choose(
    state: &ServiceState,
    request: &mut AgentSpawnPreviewIntentV1,
    existing: Option<&AgentSpawnJournalReceiptV1>,
) -> Result<Value, String> {
    if matches!(
        request.worktree,
        AgentSpawnWorktreePolicyV1::Cloud { .. }
            | AgentSpawnWorktreePolicyV1::ExistingWorkspace { .. }
    ) || request.provider_conversation_ref.as_option().is_some()
    {
        return Err("agent_spawn_request_invalid".into());
    }
    // A different provider's bypass default must never widen this request.
    request
        .permission_override
        .get_or_insert(ProviderLaunchPermissionOverrideV1::RequireApprovals);
    if let Some(receipt) = existing {
        let planned = &receipt.plan.request;
        if planned.interaction_preference != request.interaction_preference {
            return Err("agent_spawn_idempotency_conflict".into());
        }
        request.provider_id = planned.provider_id.clone();
        request.execution_profile = planned.execution_profile.clone();
        return Ok(json!({"reason":"planned"}));
    }
    let now = crate::now_ms().map_err(|_| "agent_spawn_clock_unavailable")?;
    let mut rooms = Vec::new();
    let mut signed_in = 0;
    let mut choices = Vec::new();
    for provider in state.agent_providers.provider_ids() {
        let allowed = allowed_logins(state, provider).await?;
        for account in allowed {
            let mut candidate = request.clone();
            candidate.provider_id = provider.clone();
            candidate.execution_profile = account.as_ref().map_or(
                AgentExecutionProfileV1::ProviderDefault,
                ProviderRecoveryAccountV1::execution_profile,
            );
            if !supported(state, &candidate) {
                continue;
            }
            let Some(login) = state
                .credential_profiles
                .observe_profile_login(provider, &candidate.execution_profile, now)
                .await
            else {
                continue;
            };
            if login.signed_in == Some(false) || !confirmed(state, &candidate, now).await {
                continue;
            }
            signed_in += 1;
            let model = candidate.model.as_ref().map(|m| m.as_str());
            let Some((room, notice)) =
                included_room(provider, account.as_ref(), &login, model, now)
            else {
                continue;
            };
            if (model.is_some() || candidate.effort.is_some())
                && !catalog_allows(state, &candidate, account.as_ref()).await
            {
                continue;
            }
            rooms.push(room);
            choices.push((candidate, notice));
        }
    }
    let (index, fresh) = state
        .store
        .best_provider_for_launch(request, &rooms, now)
        .await
        .map_err(crate::agent_spawn_support::store_error)?
        .ok_or(NO_ROOM)?;
    let (chosen, notice) = choices.swap_remove(index);
    *request = chosen;
    if fresh {
        Ok(notice)
    } else if signed_in == 1 {
        Ok(json!({"reason":"only_login","accountName":notice["accountName"]}))
    } else {
        Err(NO_ROOM.into())
    }
}

/// With no switching list, a direct start's selection is the entire pool.
/// A selected reference that disappeared never falls back to the system login.
async fn allowed_logins(
    state: &ServiceState,
    provider: &ProviderIdV1,
) -> Result<Vec<Option<ProviderRecoveryAccountV1>>, String> {
    use crate::agent_spawn_support::store_error;
    let policy = state
        .store
        .provider_recovery_policy(provider)
        .await
        .map_err(store_error)?;
    if let Some(policy) = policy.filter(|policy| policy.enabled && !policy.accounts.is_empty()) {
        let registered = state
            .store
            .provider_credential_profiles(provider)
            .await
            .map_err(store_error)?;
        return Ok(policy
            .accounts
            .into_iter()
            .filter(|a| registered.contains(&a.profile))
            .map(Some)
            .collect());
    }
    let channel = crate::provider_extension::app_channel().ok_or("agent_spawn_request_invalid")?;
    let selected = state
        .store
        .app_selected_accounts(provider)
        .await
        .map_err(store_error)?
        .into_iter()
        .find(|s| s.app_channel == channel);
    let Some(selected) = selected else {
        return Ok(vec![None]);
    };
    let Some(registration) = state
        .store
        .provider_credential_profile(provider, &selected.reference_id)
        .await
        .map_err(store_error)?
    else {
        return Ok(Vec::new());
    };
    let profile = registration.profile;
    let name = state
        .store
        .provider_account_names(provider)
        .await
        .map_err(store_error)?
        .into_iter()
        .find(|n| n.credential_generation == profile.credential_generation)
        .map_or(selected.reference_id, |n| n.name);
    Ok(vec![Some(ProviderRecoveryAccountV1 { profile, name })])
}

async fn confirmed(state: &ServiceState, request: &AgentSpawnPreviewIntentV1, now: i64) -> bool {
    let provider = &request.provider_id;
    let profile = &request.execution_profile;
    if state
        .credential_profiles
        .check_launch_links(provider, profile)
        .await
        .is_err()
    {
        return false;
    }
    match state
        .credential_profiles
        .launch_sign_in(provider, profile, now)
        .await
    {
        Some(answer) => answer,
        None => match state.structured_runtimes.resolve(provider) {
            Some(runtime) => runtime
                .confirm_login(provider, profile, super::LOGIN_PROBE)
                .await
                .unwrap_or(false),
            None => false,
        },
    }
}

fn supported(state: &ServiceState, request: &AgentSpawnPreviewIntentV1) -> bool {
    let provider = &request.provider_id;
    let mode = request
        .permission_override
        .unwrap_or(ProviderLaunchPermissionOverrideV1::RequireApprovals)
        .concrete();
    if request.interaction_preference.is_some() {
        return (request.send_delivery.is_none()
            || matches!(provider.as_str(), "claude" | "codex"))
            && matches!(
                state.agent_providers.launch_plan(
                    provider,
                    &mode,
                    request.model.as_ref(),
                    request.effort.as_ref(),
                    None
                ),
                Ok(Some(_))
            );
    }
    state
        .structured_runtimes
        .new_session_availability(provider)
        .is_ok()
        && matches!(
            agent_spawn_api::structured_plan(
                &state.agent_providers,
                request.interaction_preference,
                AgentProviderStructuredSessionRequestV1 {
                    provider_id: provider,
                    execution_profile: &request.execution_profile,
                    permission_mode: &mode,
                    model: request.model.as_ref(),
                    effort: request.effort.as_ref(),
                    has_setup_command: request.setup_command.is_some(),
                    provider_conversation_ref: &request.provider_conversation_ref,
                },
            ),
            Ok(Some(_))
        )
}

/// Keep every applicable window in the decision, even when paid usage
/// would hide a full one from the ordinary account meter. With no model
/// selected the provider may pick any model, including a limited one.
fn included_room(
    provider: &ProviderIdV1,
    account: Option<&ProviderRecoveryAccountV1>,
    login: &ProviderLoginObservationV1,
    model: Option<&str>,
    now: i64,
) -> Option<(ProviderLaunchRoomV1, Value)> {
    if login.signed_in == Some(false) {
        return None;
    }
    let usage = &login.usage;
    let mut windows: Vec<UsageWindowV1> = login.launch_windows(model).collect();
    if model.is_none() {
        windows.extend(usage.model_weekly.iter().map(|m| m.window));
        windows.extend(usage.group_windows.iter().map(|g| g.usage));
    } else if !usage.quota_groups.is_empty() && login.quota_group(model).is_none() {
        return None;
    }
    // A separate limit doesn't identify its models. Never assume it cannot apply.
    for limit in &usage.separate_limits {
        windows.extend([limit.five_hour, limit.weekly].into_iter().flatten());
    }
    let oldest = windows.iter().map(|w| w.captured_at_ms).min();
    if windows.iter().any(|w| {
        w.captured_at_ms > now
            || w.resets_at_ms.is_some_and(|at| at <= now)
            || !(0.0..100.0).contains(&w.used_percent)
    }) {
        return None;
    }
    let limiting = windows
        .iter()
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent));
    let weekly = login.week_left(model, now).filter(|_| usage.weekly.is_some());
    let display = weekly.or_else(|| limiting.map(|window| {
        ((100.0 - window.used_percent).floor() as u8, window.resets_at_ms)
    }));
    // A cached reading from a previous subscription must not promote a
    // pay-per-use login. The login record owns the subscription identity.
    let subscription = !matches!(provider.as_str(), "codex" | "claude") || login.account.is_some();
    let room = ProviderLaunchRoomV1 {
        provider_id: provider.clone(),
        account: account.cloned(),
        reading: limiting
            .filter(|_| subscription)
            .zip(oldest)
            .map(|(window, at)| (window.used_percent, at)),
        week: login.week(&[model], now),
    };
    Some((
        room,
        json!({
            "reason":"room", "accountName":account.map(|a| &a.name),
            "remainingPercent":display.map(|(left, _)| left),
            "weekly":weekly.is_some(), "resetsAtMs":display.and_then(|(_, reset)| reset)
        }),
    ))
}

async fn catalog_allows(
    state: &ServiceState,
    request: &AgentSpawnPreviewIntentV1,
    account: Option<&ProviderRecoveryAccountV1>,
) -> bool {
    let mut body = json!({"schemaVersion":1,"providerId":request.provider_id});
    if let Some(account) = account {
        let profile = &account.profile;
        let Ok(Some(registration)) = state
            .store
            .provider_credential_profile(&profile.provider_id, &profile.reference_id)
            .await
        else {
            return false;
        };
        if registration.profile != *profile {
            return false;
        }
        body["credentialProfile"] = json!({"referenceId":profile.reference_id,
            "profileDirectoryName":registration.profile_directory_name.as_str()});
    }
    let Ok(catalog) = provider_model_catalog::read(body, &state.structured_runtimes).await else {
        return false;
    };
    offers(
        &catalog,
        request.model.as_ref().map(|m| m.as_str()),
        request.effort.as_ref().map(|e| e.as_str()),
        request.interaction_preference.is_none(),
    )
}

fn offers(catalog: &Value, model: Option<&str>, effort: Option<&str>, chat: bool) -> bool {
    catalog["models"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|row| {
            model.map_or_else(|| row["isDefault"] == true, |id| row["value"] == id)
                && effort.is_none_or(|level| {
                    row["supportedEffortLevels"]
                        .as_array()
                        .is_some_and(|levels| levels.iter().any(|v| v == level))
                })
                && (!chat
                    || row["minimumRuntimeVersion"].is_null()
                    || version(&catalog["chatRuntimeVersion"])
                        .zip(version(&row["minimumRuntimeVersion"]))
                        .is_some_and(|(actual, minimum)| actual >= minimum))
        })
}

fn version(value: &Value) -> Option<[u64; 3]> {
    let mut parts = value.as_str()?.split('.');
    let version = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_provider_profile::login_usage::ModelUsageWindowV1;

    #[test]
    fn provider_choice_requires_an_exact_model_effort_and_runtime() {
        let catalog = json!({"chatRuntimeVersion":"2.1.9", "models":[
            {"value":"large","supportedEffortLevels":["high"],"minimumRuntimeVersion":"2.1.10"},
            {"value":"small","isDefault":true,"supportedEffortLevels":["low"]}
        ]});
        assert!(offers(&catalog, Some("large"), Some("high"), false));
        assert!(!offers(&catalog, Some("large"), Some("high"), true));
        assert!(!offers(&catalog, Some("small"), Some("high"), true));
        assert!(!offers(&catalog, Some("gone"), None, false));
        assert!(offers(&catalog, None, Some("low"), true));
        assert!(!offers(&catalog, None, Some("high"), true));
    }

    #[test]
    fn provider_choice_never_counts_paid_or_unknown_usage_as_room() {
        let account = ProviderRecoveryAccountV1 {
            profile: dure_app::ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: dure_app::ProviderIdV1::new("claude").unwrap(),
                reference_id: "west".into(),
                credential_generation: "generation-west".into(),
            },
            name: "West".into(),
        };
        let mut login = ProviderLoginObservationV1::default();
        let window = |used_percent| UsageWindowV1 {
            used_percent,
            captured_at_ms: 100,
            resets_at_ms: Some(300),
        };
        assert!(
            included_room(
                &account.profile.provider_id,
                Some(&account),
                &login,
                None,
                200
            )
            .unwrap()
            .0
            .reading
            .is_none()
        );
        login.usage.paid_usage = true;
        login.usage.weekly = Some(window(100.0));
        login.usage.five_hour = Some(window(5.0));
        assert!(
            included_room(
                &account.profile.provider_id,
                Some(&account),
                &login,
                None,
                200
            )
            .is_none()
        );
        login.usage.weekly = Some(window(20.0));
        login.usage.model_weekly.push(ModelUsageWindowV1 {
            model: "large".into(),
            window: window(100.0),
        });
        assert!(
            included_room(
                &account.profile.provider_id,
                Some(&account),
                &login,
                None,
                200
            )
            .is_none()
        );
        assert!(
            included_room(
                &account.profile.provider_id,
                Some(&account),
                &login,
                Some("large"),
                200
            )
            .is_none()
        );
        assert!(
            included_room(
                &account.profile.provider_id,
                Some(&account),
                &login,
                Some("small"),
                200
            )
            .is_some()
        );
        login.usage.five_hour = Some(window(100.0));
        assert!(
            included_room(
                &account.profile.provider_id,
                Some(&account),
                &login,
                Some("small"),
                200
            )
            .is_none()
        );
    }
}
