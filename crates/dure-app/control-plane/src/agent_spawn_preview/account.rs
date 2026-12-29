//! Account choice is a preview input. Only the chosen, generation-pinned
//! execution profile belongs in the plan, exactly as for an explicit pick.
use dure_app::{
    AgentExecutionProfileV1, AgentSpawnJournalReceiptV1, AgentSpawnPreviewIntentV1,
    AgentSpawnWorktreePolicyV1, ProviderRecoveryStore,
};
use dure_app_sqlite::AccountRun;
use serde::{Deserialize, Serialize};

use crate::ServiceState;
use crate::agent_start::proven_environment;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Choice {
    /// Nobody picked the account for this agent: the one Dure takes first
    /// among the listed ones, which can be the selected one.
    Automatic,
    /// The same from a client that can't say why Dure took another account
    /// while the selected one has room. It moves only at a limit. Clients up
    /// to 0.3.83 send it.
    AppSelected,
    Fixed,
}

impl Choice {
    /// Whether the start may use another account than the request names.
    pub(super) fn may_change(self) -> bool {
        self != Self::Fixed
    }
}

#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub(super) enum Notice {
    Limit {
        limit: crate::provider_login_observation::LaunchLimit,
        #[serde(skip_serializing_if = "Option::is_none")]
        alternative: Option<String>,
    },
    /// Dure took this account first: how much of its week is left for the
    /// agent's model, and when that week ends, when that is known.
    #[serde(rename_all = "camelCase")]
    First {
        left_percent: u8,
        #[serde(skip_serializing_if = "Option::is_none")]
        resets_at_ms: Option<i64>,
    },
    Planned,
}

/// A start whose account Dure chooses.
#[derive(Clone, Copy)]
pub(crate) struct Launch<'a> {
    pub(crate) request: &'a AgentSpawnPreviewIntentV1,
    pub(crate) root: &'a std::path::Path,
    /// Whether the account the request names is weighed too. The choice is
    /// then none when that one comes first or has no recent reading.
    pub(crate) may_stay: bool,
    /// Passes over a login with less than this left, in percent, in any of its
    /// windows (`has_included_room`).
    pub(crate) included_room: Option<f64>,
    /// Read-only observations (`agent_spawn.queue.*`) must not write recovery rows.
    pub(crate) read_only: bool,
    /// A preview can change the login, but its environment is already fixed.
    default_only: bool,
}

/// Who needs an account.
#[derive(Clone, Copy)]
pub(crate) enum Need<'a> {
    Start(Launch<'a>),
    /// An Agent to be offered another account, and the limit it is stopped at.
    /// With `offered` the choice was made: that account is the answer while it
    /// may still be used, however another would rank by now.
    Move {
        agent: &'a dure_app::AgentIdV1,
        limit: Option<crate::provider_login_observation::MoveWindow<'a>>,
        offered: Option<&'a dure_app::ProviderCredentialProfileV1>,
        terminal: bool,
    },
}

pub(super) async fn choose(
    state: &ServiceState,
    request: &mut AgentSpawnPreviewIntentV1,
    names_account: bool,
    choice: Choice,
    existing: Option<&AgentSpawnJournalReceiptV1>,
    root: &std::path::Path,
    project_set: &dure_app::EffectiveAccountSetV1,
) -> Option<Notice> {
    let source = &request.execution_profile;
    if let Some(receipt) = existing {
        let planned = &receipt.plan.request;
        if choice.may_change()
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
    // When a project account set restricts this start and the requested login
    // is outside it, an automatic choice must pick an allowed login from the
    // project's set rather than starting on the disallowed one.
    if existing.is_none()
        && project_set.is_restricted()
        && choice.may_change()
        && crate::project_accounts::check_account_start(
            state,
            project_set,
            &request.provider_id,
            source,
            now,
            false,
        )
        .await
        .is_err()
    {
        if let Ok(Some(profile)) = tokio::time::timeout(
            std::time::Duration::from_millis(650),
            alternative(state, request, model, now, root, false),
        )
        .await
        {
            request.execution_profile = profile;
        } else if !(matches!(request.worktree, AgentSpawnWorktreePolicyV1::Cloud { .. })
            && request.provider_id.as_str() == "antigravity")
            && crate::project_accounts::check_account_start(
                state,
                project_set,
                &request.provider_id,
                &AgentExecutionProfileV1::ProviderDefault,
                now,
                false,
            )
            .await
            .is_ok()
        {
            request.execution_profile = AgentExecutionProfileV1::ProviderDefault;
        }
        return None;
    }
    let login = state
        .credential_profiles
        .observe_profile_login(&request.provider_id, source, now)
        .await?;
    let Some(limit) = login.launch_limit(model, now) else {
        // The system login can't be listed. A start that names it keeps it,
        // and one that names no account takes a listed one.
        let system = matches!(source, AgentExecutionProfileV1::ProviderDefault);
        if choice != Choice::Automatic
            || existing.is_some()
            || (system && names_account)
            || !login.allows_alternative(source)
        {
            return None;
        }
        let (profile, notice) = first(state, request, model, now, root).await?;
        request.execution_profile = profile;
        return Some(notice);
    };
    if existing.is_none() && login.allows_alternative(source) {
        // Leave room for preview's own login check. Failure to establish
        // another login is never a reason to refuse the chosen one.
        if let Ok(Some(profile)) = tokio::time::timeout(
            std::time::Duration::from_millis(650),
            alternative(state, request, model, now, root, false),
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

/// With the cloud fixed and no environment named, a new preview can
/// take another login only if its default ran the project successfully.
pub(super) async fn after_task_limit(
    state: &ServiceState,
    request: &mut AgentSpawnPreviewIntentV1,
    choice: Option<Choice>,
    now: i64,
    root: &std::path::Path,
) -> Result<Notice, crate::BackendDispatchError> {
    let provider = &request.provider_id;
    let source = &request.execution_profile;
    if choice == Some(Choice::Automatic)
        && matches!(
            request.worktree,
            AgentSpawnWorktreePolicyV1::Cloud {
                environment_id: None
            }
        )
        && state
            .credential_profiles
            .observe_profile_login(provider, source, now)
            .await
            .is_some_and(|login| login.allows_alternative(source))
        && let Some(account) = candidate(
            state,
            provider,
            source,
            None,
            now,
            Need::Start(Launch {
                request,
                root,
                may_stay: false,
                included_room: Some(crate::provider_login_observation::ROOM_PERCENT),
                read_only: false,
                default_only: true,
            }),
        )
        .await
        && let Some((profile, notice)) =
            with_week(state, request, account.execution_profile(), None, now).await
    {
        request.execution_profile = profile;
        return Ok(notice);
    }
    let (alternative, message) = state
        .credential_profiles
        .cloud_task_advice(provider, source)
        .await;
    Err(crate::BackendDispatchError::terminal("cloud_task_limit")
        .with_message(&message)
        .with_details(serde_json::json!({ "alternative": alternative })))
}

/// The account to take first while the request's own has room, when that is
/// another one. The agent stays as selected without a week to say why.
async fn first(
    state: &ServiceState,
    request: &AgentSpawnPreviewIntentV1,
    model: Option<&str>,
    now: i64,
    root: &std::path::Path,
) -> Option<(AgentExecutionProfileV1, Notice)> {
    let choice = chosen(state, request, model, now, root, true, false);
    let limit = std::time::Duration::from_millis(650);
    let profile = tokio::time::timeout(limit, choice).await.ok()??;
    with_week(state, request, profile, model, now).await
}

async fn with_week(
    state: &ServiceState,
    request: &AgentSpawnPreviewIntentV1,
    profile: AgentExecutionProfileV1,
    model: Option<&str>,
    now: i64,
) -> Option<(AgentExecutionProfileV1, Notice)> {
    let login = state
        .credential_profiles
        .observe_profile_login(&request.provider_id, &profile, now)
        .await?;
    let (left_percent, resets_at_ms) = login.week_left(model, now)?;
    let notice = Notice::First {
        left_percent,
        resets_at_ms,
    };
    Some((profile, notice))
}

pub(crate) async fn alternative(
    state: &ServiceState,
    request: &AgentSpawnPreviewIntentV1,
    model: Option<&str>,
    now: i64,
    root: &std::path::Path,
    read_only: bool,
) -> Option<AgentExecutionProfileV1> {
    chosen(state, request, model, now, root, false, read_only).await
}

async fn chosen(
    state: &ServiceState,
    request: &AgentSpawnPreviewIntentV1,
    model: Option<&str>,
    now: i64,
    root: &std::path::Path,
    may_stay: bool,
    read_only: bool,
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
        now,
        Need::Start(Launch {
            request,
            root,
            may_stay,
            included_room: None,
            read_only,
            default_only: false,
        }),
    )
    .await
    .map(|account| account.execution_profile())
}

/// The login another than the request's for a task Dure itself sends to the
/// cloud: the one to take first while the request's `may_stay`.
pub(crate) async fn for_cloud(
    state: &ServiceState,
    request: &AgentSpawnPreviewIntentV1,
    now: i64,
    root: &std::path::Path,
    may_stay: bool,
    included_room: f64,
) -> Option<AgentExecutionProfileV1> {
    let source = &request.execution_profile;
    if may_stay && matches!(source, AgentExecutionProfileV1::ProviderDefault) {
        return None;
    }
    let launch = Launch {
        request,
        root,
        may_stay,
        included_room: Some(included_room),
        read_only: false,
        default_only: false,
    };
    candidate(
        state,
        &request.provider_id,
        source,
        None,
        now,
        Need::Start(launch),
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
    now: i64,
    need: Need<'_>,
) -> Option<dure_app::ProviderRecoveryAccountV1> {
    let (launch, matching, offered, moves_terminal, run) = match need {
        Need::Start(launch) => {
            let run = AccountRun::Launch(launch.request);
            (Some(launch), None, None, false, run)
        }
        Need::Move {
            agent,
            limit,
            offered,
            terminal,
        } => (None, limit, offered, terminal, AccountRun::Agent(agent)),
    };
    let cloud_root = launch.and_then(|launch| {
        matches!(
            launch.request.worktree,
            AgentSpawnWorktreePolicyV1::Cloud { .. }
        )
        .then_some(launch.root)
    });
    let terminal = match launch {
        Some(launch) => {
            cloud_root.is_none()
                && !crate::agent_spawn_api::starts_as_chat(&state.agent_providers, launch.request)
        }
        None => moves_terminal,
    };
    let may_stay = launch.is_some_and(|launch| launch.may_stay)
        && !(terminal
            && state
                .credential_profiles
                .first_setup_open(provider, source)
                .await);
    let project_set = match need {
        Need::Start(launch) => {
            crate::project_accounts::effective_set_for_start(
                state,
                &launch.request.project_id,
                launch.request.parent_agent.as_ref(),
                launch.request.parent.as_ref(),
            )
            .await
            .ok()?
            .set
        }
        Need::Move { agent, .. } => crate::project_accounts::effective_set_for_agent(state, agent)
            .await
            .ok()?,
    };
    let mut policy = if project_set.is_restricted() {
        match state.store.provider_recovery_policy(provider).await.ok()? {
            Some(global) if global.enabled => {
                crate::project_accounts::build_effective_policy(state, &project_set, &global, now)
                    .await
                    .ok()?
            }
            _ if launch.is_some()
                && crate::project_accounts::check_account_start(
                    state,
                    &project_set,
                    provider,
                    source,
                    now,
                    false,
                )
                .await
                .is_err() =>
            {
                let accounts: Vec<dure_app::ProviderRecoveryAccountV1> =
                    crate::project_accounts::allowed_start_logins(
                        state,
                        &project_set,
                        provider,
                        &[],
                        false,
                        now,
                    )
                    .await
                    .ok()?
                    .into_iter()
                    .filter_map(|(_, account)| account)
                    .collect();
                if accounts.is_empty() {
                    return None;
                }
                dure_app::ProviderRecoveryPolicyV1 {
                    schema_version: 1,
                    provider_id: provider.clone(),
                    revision: 0,
                    enabled: true,
                    accounts,
                    continue_after_reset: false,
                    groups: Vec::new(),
                    go_on_with: Vec::new(),
                    terminals_go_on_with: Vec::new(),
                    terminals_go_on_since_ms: None,
                    activated_at_ms: Some(now),
                    updated_at_ms: now,
                }
            }
            _ => return None,
        }
    } else {
        let policy = state
            .store
            .provider_recovery_policy(provider)
            .await
            .ok()??;
        if !policy.enabled || !policy.shares(source) {
            return None;
        }
        policy
    };
    if let Some(offered) = offered {
        policy
            .accounts
            .retain(|account| account.profile == *offered);
    }
    let mut pool = if launch.is_none_or(|launch| launch.read_only) {
        // Offering a move or observing the queue must not reconcile or update the recovery journal.
        state
            .credential_profiles
            .observe_recovery_pool(
                (&policy, source),
                model,
                matching,
                (&policy, &project_set),
                now,
                terminal,
            )
            .await
            .ok()?
    } else {
        crate::agent_recovery::observe_pool(
            state,
            &policy,
            (&policy, source),
            model,
            now,
            terminal,
            &project_set,
        )
        .await
        .ok()?
    };
    let excluded = &mut pool.set_aside.unusable;
    excluded.extend(pool.set_aside.other_organization);
    let own = &pool.own;
    let stays = |profile: &dure_app::ProviderCredentialProfileV1| {
        profile.is_login(source) || own.contains(profile)
    };
    // The store leaves out the login an agent comes from. One that may stay
    // comes from none.
    let leaves = if may_stay {
        // A system login on none of the listed accounts isn't weighed: the
        // start named none, so it takes a listed one.
        let weighed =
            !own.is_empty() || !matches!(source, AgentExecutionProfileV1::ProviderDefault);
        let known = pool.rooms.iter().any(|room| {
            stays(&room.usage.profile)
                && dure_app::ProviderRecoveryUsageV1::is_recent(room.usage.observed_at_ms, now)
        });
        if weighed && !known {
            return None;
        }
        excluded.retain(|profile| !stays(profile));
        &AgentExecutionProfileV1::ProviderDefault
    } else {
        source
    };
    while let Some(account) = state
        .store
        .best_launch_account(&policy, leaves, excluded, &pool.rooms, now, run)
        .await
        .ok()?
    {
        if may_stay && stays(&account.profile) {
            return None;
        }
        let target = account.execution_profile();
        if let Some(percent) = launch.and_then(|launch| launch.included_room) {
            let login = state
                .credential_profiles
                .observe_profile_login(provider, &target, now)
                .await;
            if !login.is_some_and(|login| login.has_included_room(percent)) {
                excluded.push(account.profile);
                continue;
            }
        }
        if let Some(launch) = launch
            && cloud_root.is_some()
            && provider.as_str() == "codex"
        {
            // Another login's environments say nothing about this project.
            let project = launch.request.project_id.as_str();
            let environment = proven_environment(state, provider, &target, project).await;
            if environment.is_none()
                || (launch.default_only && environment != Some(None))
                || state
                    .store
                    .codex_cloud_task_limited(&target, now)
                    .await
                    .unwrap_or(true)
            {
                excluded.push(account.profile);
                continue;
            }
        } else if let Some(root) = cloud_root {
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
                .inspect_err(|error| {
                    state
                        .credential_profiles
                        .runtime_error(provider, &target, error)
                })
                .unwrap_or(false),
            None => false,
        };
        if signed_in
            && (launch.is_some()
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
