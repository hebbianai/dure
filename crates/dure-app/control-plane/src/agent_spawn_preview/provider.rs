//! Opt-in provider selection belongs to New's locked planning step. Only
//! the resolved provider and generation-pinned login enter the spawn journal.
use dure_app::{
    AgentExecutionProfileV1, AgentProviderStructuredSessionRequestV1, AgentSpawnJournalReceiptV1,
    AgentSpawnPreviewIntentV1, AgentSpawnWorktreePolicyV1, ProviderCredentialProfileStore,
    ProviderIdV1, ProviderLaunchPermissionOverrideV1, ProviderLaunchRoomV1,
    ProviderRecoveryAccountV1, ProviderRecoveryStore,
};
use dure_provider_profile::login_evidence::ModelList;
use serde_json::{Value, json};
use tokio::time::{Instant, timeout_at};

use crate::provider_login_observation::ProviderLoginObservationV1;
use crate::{BackendDispatchError, ServiceState, agent_spawn_api, provider_model_catalog};

pub(crate) mod lookup;
pub(crate) mod suggest;

pub(crate) use suggest::Settings as AutoSettings;
use suggest::Settings;

struct Candidate {
    provider_id: ProviderIdV1,
    execution_profile: AgentExecutionProfileV1,
    settings: Settings,
}

const CHECK_TIME: std::time::Duration = std::time::Duration::from_millis(1500);
const NO_ROOM: &str = "agent_spawn_no_provider_room";

pub(super) async fn choose(
    state: &ServiceState,
    request: &mut AgentSpawnPreviewIntentV1,
    existing: Option<&AgentSpawnJournalReceiptV1>,
    project_set: &dure_app::EffectiveAccountSetV1,
) -> Result<Value, BackendDispatchError> {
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
        if request.model.is_none() && planned.provider_id.as_str() == "antigravity" {
            request.model = planned.model.clone();
        }
        request.provider_id = planned.provider_id.clone();
        request.execution_profile = planned.execution_profile.clone();
        return Ok(json!({"reason":"planned"}));
    }
    let settings = Settings::from(&*request);
    let (chosen, notice) = select(
        state,
        settings,
        Some(request),
        project_set,
        Instant::now() + CHECK_TIME,
    )
    .await?;
    request.provider_id = chosen.provider_id;
    request.execution_profile = chosen.execution_profile;
    request.model = chosen.settings.model;
    Ok(notice)
}

pub(crate) async fn check_room(
    state: &ServiceState,
    settings: Settings,
    parent_agent: Option<&dure_app::AgentSpawnParentAgentV1>,
    parent_session: Option<&dure_app::AgentSpawnParentV1>,
) -> Result<(), BackendDispatchError> {
    let start_set = crate::project_accounts::effective_set_for_start_optional_project(
        state,
        settings.project_id.as_ref(),
        parent_agent,
        parent_session,
    )
    .await?;
    select(
        state,
        settings,
        None,
        &start_set.set,
        Instant::now() + CHECK_TIME,
    )
    .await?;
    Ok(())
}

pub(crate) fn is_supported(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    execution_profile: &AgentExecutionProfileV1,
    settings: Settings,
) -> bool {
    let mut c = Candidate {
        provider_id: provider_id.clone(),
        execution_profile: execution_profile.clone(),
        settings,
    };
    supported(state, &c)
        || (c.settings.interaction_preference.is_none()
            && (c.settings.has_setup_command
                || state
                    .structured_runtimes
                    .new_session_availability(provider_id)
                    .is_err())
            && {
                c.settings.interaction_preference =
                    Some(dure_app::AgentSpawnInteractionPreferenceV1::NativeCli);
                supported(state, &c)
            })
}

/// A suggestion uses the same constraints and existing allocations, but has
/// no parent and never participates in recording a start.
async fn select(
    state: &ServiceState,
    settings: Settings,
    request: Option<&AgentSpawnPreviewIntentV1>,
    project_set: &dure_app::EffectiveAccountSetV1,
    deadline: Instant,
) -> Result<(Candidate, Value), BackendDispatchError> {
    let now = crate::now_ms().map_err(|_| "agent_spawn_clock_unavailable")?;
    let mut candidates = Vec::new();
    let mut skipped = None;
    for provider in state.agent_providers.provider_ids() {
        for (profile, account) in allowed_logins(state, provider, project_set, now).await? {
            if project_set.needs_check()
                && let Err(error) = crate::project_accounts::check_account_start(
                    state,
                    project_set,
                    provider,
                    &profile,
                    now,
                    false,
                )
                .await
            {
                skipped.get_or_insert(error);
                continue;
            }
            let candidate = Candidate {
                provider_id: provider.clone(),
                execution_profile: profile,
                settings: settings.clone(),
            };
            candidates.push((candidate, account));
        }
    }
    if candidates.is_empty()
        && let Some(error) = skipped.take()
    {
        return Err(error);
    }
    if project_set.is_restricted() && candidates.is_empty() {
        let cross_project_helper = request
            .is_some_and(|req| req.parent_agent.is_some() || req.parent.is_some())
            && project_set
                .restrictions()
                .is_some_and(|sets| sets.len() > 1);
        return Err(crate::project_accounts::not_allowed_for_set(
            project_set,
            cross_project_helper,
        ));
    }
    // New holds the name lock. A slow provider cannot take another
    // provider's turn, or extend the deadline by the size of the list.
    if request.is_none() && Instant::now() >= deadline {
        return Err(BackendDispatchError::deadline_exceeded());
    }
    let checks = candidates.iter_mut().map(|(candidate, account)| {
        check(
            state,
            candidate,
            account.as_ref(),
            now,
            deadline,
            request.map(|r| r.idempotency_key.as_str()),
        )
    });
    let results = together(checks, deadline).await;
    let mut rooms = Vec::new();
    let mut choices = Vec::new();
    let mut logins = Vec::new();
    let mut left_out = Vec::new();
    let mut checking = false;
    for (index, result) in results.into_iter().enumerate() {
        let (candidate, account) = &candidates[index];
        let mut detail = match result {
            Ok((room, notice)) => {
                let reason = match notice["reason"].as_str() {
                    Some("paid") => "paid",
                    Some("unconfirmed") => "unconfirmed",
                    Some("checking") => "checking",
                    _ => "unknown",
                };
                rooms.push(room);
                choices.push((index, notice));
                json!({"reason":reason})
            }
            Err(reason) => reason,
        };
        if detail["reason"] == "checking" {
            checking = true;
            detail["reason"] = json!("unconfirmed");
        }
        detail["providerId"] = json!(candidate.provider_id);
        detail["executionProfile"] = json!(candidate.execution_profile);
        if let Some(account) = account {
            detail["accountName"] = json!(account.name);
        }
        if detail["reason"] == "unconfirmed" {
            left_out.push(detail.clone());
        }
        logins.push(detail);
    }
    let best = state
        .store
        .best_provider_for_launch(request, &rooms, now)
        .await
        .map_err(crate::agent_spawn_support::store_error)?;
    let Some((index, fresh)) = best.filter(|(_, fresh)| *fresh || sole_login(&logins)) else {
        return Err(refusal(logins, checking, skipped, now));
    };
    let (index, mut notice) = choices.swap_remove(index);
    let chosen = candidates.swap_remove(index).0;
    if fresh {
        if !left_out.is_empty() {
            notice["leftOut"] = json!(left_out);
        }
        Ok((chosen, notice))
    } else {
        Ok((
            chosen,
            json!({"reason":"only_login","accountName":notice["accountName"]}),
        ))
    }
}

// Keep a missing account or broken launch links distinct from a read
// that may still answer. Both use the existing "unconfirmed" wire reason.
fn pending_check() -> Value {
    json!({"reason":"checking"})
}

fn refusal(
    logins: Vec<Value>,
    checking: bool,
    skipped: Option<BackendDispatchError>,
    now: i64,
) -> BackendDispatchError {
    if checking {
        return BackendDispatchError::retry_same(
            dure_app::PROVIDER_CHECKING_CODE,
            "Dure is still checking accounts.",
        )
        .with_details(json!({"logins":logins}));
    }
    if !logins.iter().any(|v| v["reason"] == "limit")
        && let Some(error) = skipped
    {
        return error;
    }
    no_room(logins, now)
}

async fn together<T>(
    checks: impl Iterator<Item = impl Future<Output = Result<T, Value>>>,
    deadline: Instant,
) -> Vec<Result<T, Value>> {
    futures_util::future::join_all(checks.map(|check| async move {
        timeout_at(deadline, check)
            .await
            .unwrap_or_else(|_| Err(pending_check()))
    }))
    .await
}

// Only the POSIX launcher installs Antigravity's turn-end plugin.
fn reports_turn_end(provider: &str, windows: bool) -> bool {
    !windows || provider != "antigravity"
}

fn sole_login(logins: &[Value]) -> bool {
    sole_login_on_host(logins, cfg!(windows))
}

fn sole_login_on_host(logins: &[Value], windows: bool) -> bool {
    logins
        .iter()
        .filter(|entry| match entry["reason"].as_str() {
            Some("signed_out" | "not_installed" | "first_setup_open") => false,
            // Other unsupported requests still count: they may be a model,
            // effort or permission mismatch on an otherwise usable login.
            Some("unsupported") => entry["providerId"]
                .as_str()
                .is_none_or(|id| reports_turn_end(id, windows)),
            _ => true,
        })
        .count()
        == 1
}

fn no_room(logins: Vec<Value>, now: i64) -> BackendDispatchError {
    let next = logins
        .iter()
        .filter_map(|entry| entry["limit"]["resetsAtMs"].as_i64())
        .filter(|at| *at > now)
        .min();
    let mut details = json!({"logins":logins});
    if let Some(next) = next {
        details["nextRoomAtMs"] = json!(next);
    }
    BackendDispatchError::terminal(NO_ROOM)
        .with_message("Dure can’t tell which has room now. Choose a provider.")
        .with_details(details)
}

async fn check(
    state: &ServiceState,
    candidate: &mut Candidate,
    account: Option<&ProviderRecoveryAccountV1>,
    now: i64,
    deadline: Instant,
    start_key: Option<&str>,
) -> Result<(ProviderLaunchRoomV1, Value), Value> {
    let provider = &candidate.provider_id;
    let profile = &candidate.execution_profile;
    if state.credential_profiles.program_missing(provider) {
        return Err(json!({"reason":"not_installed"}));
    }
    let unconfirmed = || json!({"reason":"unconfirmed"});
    let signed_out = || json!({"reason":"signed_out"});
    let unsupported = || json!({"reason":"unsupported"});
    if profile.reference_id().is_some() && account.is_none() {
        return Err(unconfirmed());
    }
    // In a terminal the task would wait behind the provider's own questions.
    if candidate.settings.interaction_preference.is_some()
        && state
            .credential_profiles
            .first_setup_open(provider, profile)
            .await
    {
        return Err(json!({"reason":"first_setup_open"}));
    }
    if !reports_turn_end(provider.as_str(), cfg!(windows)) {
        return Err(unsupported());
    }
    let login = state
        .credential_profiles
        .observe_profile_login(provider, profile, now)
        .await
        .ok_or_else(unconfirmed)?;
    if login.signed_in == Some(false) {
        return Err(signed_out());
    }
    let requested = candidate.settings.model.as_ref().map(|m| m.as_str());
    let model = quota_model(provider, requested)?;
    let automatic_group = requested.is_none() && model.is_some();
    let mut room = included_room(provider, account, &login, model, now)?;
    if !automatic_group && !supported(state, candidate) {
        return Err(unsupported());
    }
    state
        .credential_profiles
        .check_launch_links(provider, profile)
        .await
        .map_err(|_| unconfirmed())?;
    if Instant::now() >= deadline {
        return apply_check_result(room, Some(pending_check()), automatic_group);
    }
    let needs_catalog = model.is_some() || candidate.settings.effort.is_some();
    let mut inconclusive = None;
    let mut refreshing = false;
    let source = lookup::Source::new(state, provider, profile);
    room.0.superseded_sign_out_at_ms = source.check_report(&login, now).await?;
    let listing = if let Some(key) = start_key {
        let answer = source
            .prepare(
                &state.provider_suggestions.late,
                &login,
                key,
                needs_catalog,
                now,
                deadline,
            )
            .await?;
        room.0.login_expires_at_ms = answer.expiry;
        if answer.timed_out {
            inconclusive = Some(pending_check());
        } else if !answer.confirmed || (needs_catalog && answer.models.is_none()) {
            inconclusive = Some(unconfirmed());
        }
        answer.models
    } else {
        // A managed profile's old list can only hint at an unnamed model.
        // Explicit choices and the actual launch require their own checks.
        let allow_hint = automatic_group && candidate.settings.effort.is_none();
        let models = source
            .suggest(
                &login,
                now,
                needs_catalog,
                allow_hint,
                &mut room.0,
                deadline,
            )
            .await;
        match models {
            Ok(Some(ModelList::Current(list))) => Some(list),
            Ok(Some(ModelList::Refreshing(list))) => {
                refreshing = true;
                Some(list)
            }
            Ok(None) => {
                inconclusive = needs_catalog.then(unconfirmed);
                None
            }
            Err(reason) if reason["reason"] == "checking" => {
                inconclusive = Some(reason);
                None
            }
            Err(reason) => return Err(reason),
        }
    };
    if let Some(catalog) = listing {
        let effort = candidate.settings.effort.as_ref().map(|e| e.as_str());
        let chat = candidate.settings.interaction_preference.is_none();
        if automatic_group {
            let id = gemini_model(&catalog, effort, chat).ok_or_else(|| {
                if refreshing {
                    unconfirmed()
                } else {
                    unsupported()
                }
            })?;
            candidate.settings.model =
                Some(dure_app::AgentSpawnModelSelectionV1::parse(id).map_err(|_| unsupported())?);
            if !supported(state, candidate) {
                return Err(unsupported());
            }
        } else if !offers(&catalog, model, effort, chat) {
            if !refreshing {
                return Err(unsupported());
            }
            inconclusive = Some(unconfirmed());
        }
    }
    apply_check_result(room, inconclusive, automatic_group)
}

fn apply_check_result(
    mut room: (ProviderLaunchRoomV1, Value),
    inconclusive: Option<Value>,
    automatic_group: bool,
) -> Result<(ProviderLaunchRoomV1, Value), Value> {
    if let Some(mut reason) = inconclusive {
        // No answer is never evidence of sign-in or spare room. The ordinary
        // start can still validate this exact login if no other is possible.
        if automatic_group {
            return Err(reason);
        }
        room.0.reading = None;
        room.1["reason"] = reason["reason"].take();
    }
    Ok(room)
}

/// Automatic choices can spend only the Gemini allowance on Antigravity.
/// An explicit service and model bypass the selector altogether.
fn quota_model<'a>(
    provider: &ProviderIdV1,
    model: Option<&'a str>,
) -> Result<Option<&'a str>, Value> {
    if provider.as_str() != "antigravity" {
        return Ok(model);
    }
    let model = model.unwrap_or("gemini");
    if dure_app::quota_family_word(model).as_deref() != Some("gemini") {
        return Err(json!({"reason":"unsupported"}));
    }
    Ok(Some(model))
}

fn gemini_model<'a>(catalog: &'a Value, effort: Option<&str>, chat: bool) -> Option<&'a str> {
    catalog["models"]
        .as_array()?
        .iter()
        .filter_map(|row| row["value"].as_str())
        .find(|id| {
            dure_app::quota_family_word(id).as_deref() == Some("gemini")
                && offers(catalog, Some(id), effort, chat)
        })
}

/// With no switching list, a direct start's selection is the entire pool.
/// A selected reference that disappeared never falls back to the system login.
/// When a project account set restricts the start, ONLY logins allowed by that
/// set enter the pool.
async fn allowed_logins(
    state: &ServiceState,
    provider: &ProviderIdV1,
    project_set: &dure_app::EffectiveAccountSetV1,
    now: i64,
) -> Result<Vec<(AgentExecutionProfileV1, Option<ProviderRecoveryAccountV1>)>, BackendDispatchError>
{
    use crate::agent_spawn_support::store_error;
    // A supported sign-in check may time out. A service without a check
    // must never enter the pool, even under the single-login rule.
    let system_login = matches!(provider.as_str(), "claude" | "codex");
    let account_check = dure_app::provider_account_invocation_v1(provider.as_str())
        .zip(dure_app::provider_credential_environment_policy_v1(
            provider.as_str(),
        ))
        .is_some_and(|(invocation, environment)| {
            !invocation.status_arguments().is_empty()
                && environment
                    .state_roots()
                    .contains(&invocation.state_variable())
        });
    if !system_login && !account_check {
        return Ok(Vec::new());
    }
    let policy = state
        .store
        .provider_recovery_policy(provider)
        .await
        .map_err(store_error)?;
    if let Some(sets) = project_set.restrictions() {
        // Enumerate the set first. Selection checks the complete boundary before
        // probing room so it can explain a login taken out by a keep.
        let grants = dure_app::EffectiveAccountSetV1::Restricted(sets.to_vec());
        let preferred = policy
            .as_ref()
            .map(|p| p.accounts.as_slice())
            .unwrap_or(&[]);
        return crate::project_accounts::allowed_start_logins(
            state,
            &grants,
            provider,
            preferred,
            system_login,
            now,
        )
        .await;
    }
    if let Some(policy) = policy.filter(|policy| policy.enabled && !policy.accounts.is_empty()) {
        return Ok(policy
            .accounts
            .into_iter()
            .map(|a| (a.execution_profile(), Some(a)))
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
        // The invocation can check only a selected profile.
        return Ok(if system_login {
            vec![(AgentExecutionProfileV1::ProviderDefault, None)]
        } else {
            Vec::new()
        });
    };
    let Some(registration) = state
        .store
        .provider_credential_profile(provider, &selected.reference_id)
        .await
        .map_err(store_error)?
    else {
        return Ok(vec![(
            AgentExecutionProfileV1::CredentialReference {
                reference_id: selected.reference_id,
                credential_generation: None,
            },
            None,
        )]);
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
    let account = ProviderRecoveryAccountV1 { profile, name };
    Ok(vec![(account.execution_profile(), Some(account))])
}

fn supported(state: &ServiceState, request: &Candidate) -> bool {
    let provider = &request.provider_id;
    let mode = request
        .settings
        .permission_override
        .unwrap_or(ProviderLaunchPermissionOverrideV1::RequireApprovals)
        .concrete();
    if request.settings.interaction_preference.is_some() {
        return (request.settings.send_delivery.is_none()
            || matches!(provider.as_str(), "claude" | "codex"))
            && matches!(
                state.agent_providers.launch_plan(
                    provider,
                    &mode,
                    request.settings.model.as_ref(),
                    request.settings.effort.as_ref(),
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
                request.settings.interaction_preference,
                AgentProviderStructuredSessionRequestV1 {
                    provider_id: provider,
                    execution_profile: &request.execution_profile,
                    permission_mode: &mode,
                    model: request.settings.model.as_ref(),
                    effort: request.settings.effort.as_ref(),
                    has_setup_command: request.settings.has_setup_command,
                    provider_conversation_ref: &Default::default(),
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
) -> Result<(ProviderLaunchRoomV1, Value), Value> {
    let usage = &login.usage;
    let mut windows: Vec<_> = login.named_launch_windows(model).collect();
    if model.is_none() {
        windows.extend(usage.model_weekly.iter().map(|m| ("weekly", m.window)));
    }
    let group = login.quota_group(model);
    let group_windows = || {
        usage
            .group_windows
            .iter()
            .filter(|w| Some(w.group.as_str()) == group)
    };
    // Missing group evidence cannot erase a known global limit.
    let missing_group = (provider.as_str() == "antigravity"
        || !usage.quota_groups.is_empty()
        || !usage.group_windows.is_empty())
        && group_windows().next().is_none();
    // A separate limit doesn't identify its models. Never assume it cannot apply.
    for limit in &usage.separate_limits {
        windows.extend(limit.five_hour.map(|w| ("5h", w)));
        windows.extend(limit.weekly.map(|w| ("weekly", w)));
    }
    if let Some((kind, full)) = windows
        .iter()
        .filter(|(_, w)| w.used_percent >= 100.0 && w.resets_at_ms.is_none_or(|at| at > now))
        .max_by_key(|(_, w)| w.resets_at_ms.unwrap_or(i64::MAX))
    {
        let limit = login
            .launch_limit(model, now)
            .filter(|limit| Some(limit.resets_at_ms) == full.resets_at_ms)
            .map_or_else(
                || json!({"window":kind, "resetsAtMs":full.resets_at_ms}),
                |limit| json!(limit),
            );
        return Err(json!({"reason":"limit", "limit":limit}));
    }
    if windows.iter().any(|(_, w)| {
        w.captured_at_ms > now
            || w.resets_at_ms.is_some_and(|at| at <= now)
            || !(0.0..100.0).contains(&w.used_percent)
    }) {
        return Err(json!({"reason":"unknown"}));
    }
    let limiting = windows
        .iter()
        .max_by(|(_, a), (_, b)| a.used_percent.total_cmp(&b.used_percent));
    let weekly = login
        .week_left(model, now)
        .filter(|_| usage.weekly.is_some());
    let display = weekly.or_else(|| {
        limiting.map(|(_, w)| ((100.0 - w.used_percent).floor() as u8, w.resets_at_ms))
    });
    // A cached reading from a previous subscription cannot promote a paid login.
    let subscription = !login.pay_by_use
        && (!matches!(provider.as_str(), "codex" | "claude") || login.account.is_some());
    let room = ProviderLaunchRoomV1 {
        superseded_sign_out_at_ms: None,
        provider_id: provider.clone(),
        account: account.cloned(),
        reading: limiting
            .filter(|_| subscription && !missing_group)
            .zip(windows.iter().map(|(_, w)| w.captured_at_ms).min())
            .map(|((_, window), at)| (window.used_percent, at)),
        week: login.week(&[model], now).or_else(|| {
            let weekly = group_windows().find(|w| w.window == "weekly")?;
            Some(dure_app::ProviderAccountWeekV1 {
                ends_at_ms: weekly.usage.resets_at_ms?,
                spares_other_model: false,
            })
        }),
        login_expires_at_ms: None,
    };
    Ok((
        room,
        json!({
            "reason":if login.pay_by_use {"paid"} else {"room"}, "accountName":account.map(|a| &a.name),
            "leftPercent":display.map(|(left, _)| left),
            "window":if weekly.is_some() {Some("weekly")} else {limiting.map(|(kind,_)| *kind)},
            "resetsAtMs":display.and_then(|(_, reset)| reset)
        }),
    ))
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
    use dure_provider_profile::login_usage::{ModelUsageWindowV1, UsageWindowV1};

    /// The fixture's own home, where no check may run a provider program.
    async fn without_programs() -> (tempfile::TempDir, ServiceState) {
        fixture(None).await
    }

    async fn fixture(
        installed: Option<&'static [&'static str]>,
    ) -> (tempfile::TempDir, ServiceState) {
        use crate::provider_credential_profile::{
            ProviderCredentialLaunchFailureV1, ProviderCredentialProfileLaunchPreparer,
            ProviderCredentialProfileRegistry,
        };
        use std::sync::Arc;

        struct NoProgram(std::path::PathBuf, Option<&'static [&'static str]>);
        impl ProviderCredentialProfileLaunchPreparer for NoProgram {
            fn program_missing(&self, provider: &ProviderIdV1) -> bool {
                self.1
                    .is_some_and(|installed| !installed.contains(&provider.as_str()))
            }

            fn platform_home(&self) -> Option<&std::path::Path> {
                Some(&self.0)
            }

            fn prepare(
                &self,
                _: &ProviderIdV1,
                _: &std::path::Path,
            ) -> Result<
                dure_provider_profile::PreparedProviderProfileLaunch,
                ProviderCredentialLaunchFailureV1,
            > {
                panic!("an expired check must not prepare a program")
            }

            fn login_signed_in<'a>(
                &'a self,
                provider: &'a ProviderIdV1,
                _: &'a hmux_client::ProviderStateEnvironment,
                _: i64,
            ) -> std::pin::Pin<Box<dyn Future<Output = Option<bool>> + Send + 'a>> {
                if self.1.is_some() {
                    return Box::pin(
                        async move { (provider.as_str() == "claude").then_some(true) },
                    );
                }
                panic!("an expired check must not probe the login")
            }
        }

        let (root, mut state) = crate::service_fixture::goal_runtime_fixture().await;
        state.credential_profiles =
            Arc::new(ProviderCredentialProfileRegistry::with_launch_preparer(
                root.path().to_path_buf(),
                state.store.clone(),
                Arc::new(NoProgram(root.path().to_path_buf(), installed)),
            ));
        (root, state)
    }

    fn default_login(provider: &str, settings: Value) -> Candidate {
        Candidate {
            provider_id: ProviderIdV1::new(provider).unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            settings: serde_json::from_value(settings).unwrap(),
        }
    }

    async fn select_fixture_account(
        root: &std::path::Path,
        state: &ServiceState,
        provider: &str,
    ) -> AgentExecutionProfileV1 {
        use crate::provider_credential_profile::RegisterProviderCredentialProfileBodyV1;

        let directory = format!("{provider}-one");
        dure_private_files::create_private_folders(&root.join("accounts").join(&directory))
            .unwrap();
        let profile = state
            .credential_profiles
            .register(RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: provider.into(),
                reference_id: "one".into(),
                profile_directory_name: directory,
            })
            .await
            .unwrap();
        state
            .store
            .put_app_selected_accounts(&dure_app::AppSelectedAccountsV1 {
                schema_version: 1,
                app_channel: crate::provider_extension::app_channel().unwrap(),
                accounts: [(profile.provider_id, profile.reference_id.clone())].into(),
            })
            .await
            .unwrap();
        AgentExecutionProfileV1::CredentialReference {
            reference_id: profile.reference_id,
            credential_generation: Some(profile.credential_generation),
        }
    }

    #[tokio::test]
    async fn provider_choice_account_invocation_needs_a_selected_profile() {
        let (root, state) = without_programs().await;
        let provider = ProviderIdV1::new("antigravity").unwrap();
        assert!(
            allowed_logins(
                &state,
                &provider,
                &dure_app::EffectiveAccountSetV1::Unrestricted,
                200
            )
            .await
            .unwrap()
            .is_empty()
        );
        let selected = select_fixture_account(root.path(), &state, "antigravity").await;
        let logins = allowed_logins(
            &state,
            &provider,
            &dure_app::EffectiveAccountSetV1::Unrestricted,
            200,
        )
        .await
        .unwrap();
        assert_eq!(logins.len(), 1);
        assert_eq!(logins[0].0, selected);
        assert!(logins[0].1.is_some());
    }

    #[tokio::test]
    async fn provider_choice_skips_a_registered_kimi_login_even_alone_in_terminal() {
        const CASES: [&[&str]; 2] = [&["kimi"], &["kimi", "claude"]];
        for installed in CASES {
            let (root, mut state) = fixture(Some(installed)).await;
            state.agent_providers = std::sync::Arc::new(
                crate::provider_extension::test_local_agent_provider_registry(),
            );
            let profile = select_fixture_account(root.path(), &state, "kimi").await;
            let mut manual = default_login(
                "kimi",
                json!({"schemaVersion":1, "interactionPreference":"native_cli"}),
            );
            manual.execution_profile = profile;
            assert!(supported(&state, &manual));
            let choice = select(
                &state,
                manual.settings,
                None,
                &dure_app::EffectiveAccountSetV1::Unrestricted,
                Instant::now() + CHECK_TIME,
            )
            .await;
            if installed.len() == 1 {
                let error = choice.map(|(_, notice)| notice).unwrap_err();
                assert_eq!(error.code, NO_ROOM);
                assert!(
                    error.details.unwrap()["logins"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|login| login["reason"] == "not_installed")
                );
            } else {
                // A service with no check cannot block the only other login.
                let (selected, notice) = choice.unwrap();
                assert_eq!(selected.provider_id.as_str(), "claude");
                assert_eq!(notice["reason"], "only_login");
            }
        }
    }

    #[tokio::test]
    async fn provider_choice_leaves_out_a_terminal_login_whose_first_setup_is_open() {
        let (root, state) = without_programs().await;
        let cache = root.path().join(".gemini/antigravity-cli/cache");
        std::fs::create_dir_all(&cache).unwrap();
        let answered = |done: bool| {
            std::fs::write(
                cache.join("onboarding.json"),
                json!({"onboardingComplete":done}).to_string(),
            )
            .unwrap();
        };
        let reason = async |settings: Value| {
            let mut candidate = default_login("antigravity", settings);
            check(
                &state,
                &mut candidate,
                None,
                200,
                Instant::now(),
                Some("start"),
            )
            .await
            .unwrap_err()
        };
        let terminal = || json!({"schemaVersion":1, "interactionPreference":"native_cli"});
        answered(false);
        let open = reason(terminal()).await;
        assert_eq!(open["reason"], "first_setup_open");
        // It can't take the task, so the other login is the only one.
        assert!(sole_login(&[open, json!({"reason":"unknown"})]));
        // A Chat needs no setup, and a finished one no longer matters.
        let expected = if cfg!(windows) {
            "unsupported"
        } else {
            "checking"
        };
        assert_eq!(reason(json!({"schemaVersion":1})).await["reason"], expected);
        answered(true);
        assert_eq!(reason(terminal()).await["reason"], expected);
    }

    #[tokio::test]
    async fn provider_choice_deadline_after_folder_checks_leaves_an_ordinary_login_inconclusive() {
        let (_root, state) = without_programs().await;
        let mut candidate = default_login(
            "codex",
            json!({"schemaVersion":1, "interactionPreference":"native_cli"}),
        );
        let (room, notice) = check(
            &state,
            &mut candidate,
            None,
            200,
            Instant::now(),
            Some("start"),
        )
        .await
        .unwrap();
        assert!(room.reading.is_none());
        assert_eq!(notice["reason"], "checking");
        assert!(sole_login(&[notice]));
    }

    #[test]
    fn provider_choice_requires_an_exact_model_effort_and_runtime() {
        let catalog = json!({"chatRuntimeVersion":"2.1.9", "models":[
            {"value":"large","supportedEffortLevels":["high"],"minimumRuntimeVersion":"2.1.10"},
            {"value":"small","isDefault":true,"supportedEffortLevels":["low"]},
            {"value":"default","minimumRuntimeVersion":"2.1.10"}
        ]});
        assert!(!offers(&catalog, Some("default"), None, true));
        assert!(offers(&catalog, Some("large"), Some("high"), false));
        assert!(!offers(&catalog, Some("large"), Some("high"), true));
        assert!(!offers(&catalog, Some("small"), Some("high"), true));
        assert!(!offers(&catalog, Some("gone"), None, false));
        assert!(offers(&catalog, None, Some("low"), true));
        assert!(!offers(&catalog, None, Some("high"), true));
    }

    fn window(used_percent: f64) -> UsageWindowV1 {
        UsageWindowV1 {
            used_percent,
            captured_at_ms: 100,
            resets_at_ms: Some(300),
        }
    }

    #[tokio::test]
    async fn provider_choice_grok_room_and_a_listed_model_do_not_prove_a_launch_login() {
        let (_root, state) = without_programs().await;
        let grok = ProviderIdV1::new("grok").unwrap();
        let model = Some("listed-model");
        let catalog = json!({"models":[{"value":"listed-model","supportedEffortLevels":["high"]}]});
        assert!(offers(&catalog, model, Some("high"), false));
        let mut login = ProviderLoginObservationV1::default();
        login.usage.weekly = Some(window(5.0));
        let (room, _) = included_room(&grok, None, &login, model, 200).unwrap();
        assert!(room.reading.is_some());
        assert!(login.signed_in.is_none());

        // An older selection cannot turn this service into the only login
        // or prevent a different service from being the only ordinary one.
        let claude = ProviderIdV1::new("claude").unwrap();
        for accounts in [vec![], vec![(grok.clone(), "saved".to_owned())]] {
            state
                .store
                .put_app_selected_accounts(&dure_app::AppSelectedAccountsV1 {
                    schema_version: 1,
                    app_channel: crate::provider_extension::app_channel().unwrap(),
                    accounts: accounts.into_iter().collect(),
                })
                .await
                .unwrap();
            let mut logins = allowed_logins(
                &state,
                &grok,
                &dure_app::EffectiveAccountSetV1::Unrestricted,
                200,
            )
            .await
            .unwrap();
            assert!(logins.is_empty());
            logins.extend(
                allowed_logins(
                    &state,
                    &claude,
                    &dure_app::EffectiveAccountSetV1::Unrestricted,
                    200,
                )
                .await
                .unwrap(),
            );
            assert_eq!(
                logins,
                vec![(AgentExecutionProfileV1::ProviderDefault, None)]
            );
        }
    }

    #[test]
    fn provider_choice_never_counts_paid_or_unknown_usage_as_room() {
        let id = ProviderIdV1::new("claude").unwrap();
        let mut login = ProviderLoginObservationV1::default();
        let room =
            |login: &ProviderLoginObservationV1, model| included_room(&id, None, login, model, 200);
        assert!(room(&login, None).unwrap().0.reading.is_none());
        login.usage.paid_usage = true;
        login.usage.weekly = Some(window(100.0));
        login.usage.five_hour = Some(window(5.0));
        assert_eq!(room(&login, None).unwrap_err()["limit"]["window"], "weekly");
        login.usage.weekly = Some(window(20.0));
        login.usage.model_weekly.push(ModelUsageWindowV1 {
            model: "large".into(),
            window: window(100.0),
        });
        assert!(room(&login, None).is_err());
        assert!(room(&login, Some("large")).is_err());
        assert!(room(&login, Some("small")).is_ok());
        login.usage.five_hour = Some(window(100.0));
        let full = room(&login, Some("small")).unwrap_err();
        assert_eq!(full["limit"]["window"], "5h");
        login.usage.five_hour = None;
        login.pay_by_use = true;
        let (paid, notice) = room(&login, Some("small")).unwrap();
        assert!(paid.reading.is_none());
        assert_eq!(notice["reason"], "paid");
        let error = no_room(
            vec![full, json!({"reason":"unknown"}), json!({"reason":"paid"})],
            200,
        );
        let details = error.details.unwrap();
        assert_eq!(details["logins"].as_array().unwrap().len(), 3);
        assert_eq!(details["nextRoomAtMs"], 300);
    }

    #[test]
    fn provider_choice_needs_turn_end_reports_on_the_execution_host() {
        let eligible = |windows| {
            ["antigravity", "claude"]
                .into_iter()
                .filter(|provider| reports_turn_end(provider, windows))
                .collect::<Vec<_>>()
        };
        assert_eq!(eligible(true), ["claude"]);
        assert_eq!(eligible(false), ["antigravity", "claude"]);

        let mut logins = [
            json!({"providerId":"antigravity","reason":"unsupported"}),
            json!({"providerId":"claude","reason":"unknown"}),
        ];
        assert!(sole_login_on_host(&logins, true));
        assert!(!sole_login_on_host(&logins, false));
        assert!(!sole_login_on_host(&logins[..1], true));
        logins[0]["providerId"] = json!("codex");
        assert!(!sole_login_on_host(&logins, true));
    }

    #[test]
    fn provider_choice_pins_a_listed_gemini_model_and_only_counts_its_quota_group() {
        use dure_provider_profile::login_usage::GroupUsageWindowV1;
        let catalog = json!({"models":[{"value":"other"}, {"value":"gemini-test","supportedEffortLevels":["high"]}]});
        let model = gemini_model(&catalog, Some("high"), true);
        assert_eq!(model, Some("gemini-test"));
        assert_eq!(gemini_model(&catalog, Some("max"), true), None);
        let id = ProviderIdV1::new("antigravity").unwrap();
        assert_eq!(quota_model(&id, None).unwrap(), Some("gemini"));
        assert_eq!(quota_model(&id, model).unwrap(), model);
        for other in ["claude-test", "gpt-test"] {
            assert!(quota_model(&id, Some(other)).is_err());
        }
        let group = |name: &str, used| GroupUsageWindowV1 {
            group: name.into(),
            window: "5h".into(),
            usage: window(used),
        };
        for (gemini, other) in [(10.0, 100.0), (100.0, 10.0)] {
            let mut login = ProviderLoginObservationV1::default();
            login.usage.group_windows =
                vec![group("Other models", other), group("Gemini Models", gemini)];
            for selected in [Some("gemini"), model] {
                let result = included_room(&id, None, &login, selected, 200);
                if gemini == 100.0 {
                    assert_eq!(result.unwrap_err()["reason"], "limit");
                } else {
                    let (room, notice) = result.unwrap();
                    assert!(
                        apply_check_result(
                            (room.clone(), notice.clone()),
                            Some(pending_check()),
                            true
                        )
                        .is_err()
                    );
                    assert_eq!(room.reading, Some((10.0, 100)));
                    assert_eq!(notice["window"], "5h");
                    assert_eq!(notice["leftPercent"], 90);
                }
            }
        }
    }

    #[test]
    fn provider_choice_missing_group_keeps_global_limit_and_expired_windows_never_set_retry() {
        let id = ProviderIdV1::new("antigravity").unwrap();
        let mut login = ProviderLoginObservationV1::default();
        login.usage.quota_groups.push("Gemini Models".into());
        let room = |login: &ProviderLoginObservationV1| {
            included_room(&id, None, login, Some("gemini"), 200)
        };
        login.usage.weekly = Some(window(20.0));
        assert!(room(&login).unwrap().0.reading.is_none());
        login.usage.five_hour = Some(window(100.0));
        let future = room(&login).unwrap_err();
        assert_eq!(future["limit"]["window"], "5h");
        login.usage.five_hour.as_mut().unwrap().resets_at_ms = Some(150);
        let expired = room(&login).unwrap_err();
        assert_eq!(expired["reason"], "unknown");
        assert!(
            no_room(vec![expired.clone()], 200)
                .details
                .unwrap()
                .get("nextRoomAtMs")
                .is_none()
        );
        let details = no_room(vec![expired, future], 200).details.unwrap();
        assert_eq!(details["nextRoomAtMs"], 300);
        login.usage.weekly = Some(window(100.0));
        assert_eq!(room(&login).unwrap_err()["limit"]["window"], "weekly");
    }

    #[tokio::test]
    async fn provider_choice_slow_checks_share_one_deadline_and_leave_the_quick_answer() {
        let checks = [false, true, false].into_iter().map(|quick| async move {
            if !quick {
                std::future::pending::<()>().await;
            }
            tokio::task::yield_now().await;
            Ok(42)
        });
        let results = together(
            checks,
            Instant::now() + std::time::Duration::from_millis(100),
        )
        .await;
        assert_eq!(results[1], Ok(42));
        assert_eq!(results[0], Err(pending_check()));
        assert_eq!(results[2], results[0]);
    }

    #[test]
    fn provider_choice_unfinished_check_precedes_kept_account_refusal() {
        let kept = || {
            Some(BackendDispatchError::terminal(
                "project_accounts_not_allowed",
            ))
        };
        let logins = vec![json!({"reason":"unconfirmed"})];
        assert_eq!(
            refusal(logins.clone(), true, kept(), 100).code,
            "agent_spawn_provider_checking"
        );
        assert_eq!(
            refusal(logins, false, kept(), 100).code,
            "project_accounts_not_allowed"
        );
    }

    #[test]
    fn provider_choice_only_confirmed_absences_leave_one_login() {
        let paid = json!({"reason":"paid"});
        for reason in ["unconfirmed", "unsupported", "unknown", "limit"] {
            assert!(!sole_login(&[paid.clone(), json!({"reason":reason})]));
        }
        assert!(sole_login(&[paid, json!({"reason":"signed_out"})]));
        assert!(sole_login(&[
            json!({"providerId":"claude","reason":"unknown"}),
            json!({"providerId":"codex","reason":"not_installed"}),
        ]));
    }
}
