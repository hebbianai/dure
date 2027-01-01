mod account;
#[cfg(all(test, windows))]
mod changeable_folder_tests;
#[cfg(all(test, unix))]
mod occupied_folder_tests;
mod provider;
pub(crate) use account::{Choice as AccountChoice, Need, alternative, candidate, for_cloud};
pub(crate) use provider::work::CAPABILITY as WORK_LEVEL_CAPABILITY;
pub(crate) use provider::{
    AutoSettings, catalog_levels, check_room as check_auto_provider_room,
    is_supported as provider_plan_supported, lookup, suggest,
};

use super::*;
use crate::agent_spawn_parent_claim::{self, AgentSpawnParentClaimV1, ParentFields};
use crate::agent_spawn_worktree::{AgentSpawnPreviewWorktree, normalize_agent_spawn_worktree};
use dure_app::AgentSpawnJournalStore;

/// A setup command on Windows runs in the bash of Git for Windows.
pub(crate) const SETUP_NEEDS_GIT_FOR_WINDOWS: &str = "agent_spawn_setup_git_for_windows_missing";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AgentSpawnPreviewBody {
    schema_version: u16,
    idempotency_key: String,
    #[serde(default)]
    include_presentation_project: bool,
    /// Adds `startFolder` (the subfolder inside the checkout recorded at
    /// preview, or null when starting at the root) for clients that advertise
    /// `agent_spawn.start_folder.v1`.
    #[serde(default)]
    include_start_folder: bool,
    #[serde(default)]
    project_id: Option<ProjectIdV1>,
    #[serde(default)]
    project_path: Option<String>,
    provider_id: ProviderIdV1,
    work_level: Option<dure_app::WorkLevelRequestV1>,
    /// None names no account: the start takes the system login, or the first
    /// listed account when Dure may choose.
    execution_profile: Option<AgentExecutionProfileV1>,
    account_choice: Option<account::Choice>,
    agent_name: String,
    worktree: AgentSpawnPreviewWorktree,
    #[serde(default)]
    provider_conversation_ref: AgentProviderConversationPlanV1,
    /// agent_spawn.conversation_fork.v1. Only the backend may allocate a child ID.
    provider_conversation_fork: Option<ConversationFork>,
    #[serde(default)]
    permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    prompt_digest: Option<AgentSpawnPromptDigestV1>,
    #[serde(default)]
    setup_command: Option<WorkflowSessionPrelaunchCommandV1>,
    #[serde(default)]
    model: Option<AgentSpawnModelSelectionV1>,
    #[serde(default)]
    effort: Option<AgentSpawnEffortSelectionV1>,
    #[serde(default)]
    interaction_preference: Option<AgentSpawnInteractionPreferenceV1>,
    #[serde(default)]
    parent: Option<AgentSpawnParentV1>,
    #[serde(default)]
    parent_agent: Option<AgentSpawnParentAgentV1>,
    /// The agent on a computer that started this Run over its profile
    /// (`client_outbox.v1`); recorded and inert.
    #[serde(default)]
    parent_client: Option<AgentSpawnParentClientV1>,
    /// What the caller knows about its parent, recorded from the backend's
    /// binding authority (agent_spawn.parent_claim.v1). It replaces
    /// `parent` and `parentAgent`, which record what the caller reports.
    #[serde(default)]
    parent_claim: Option<AgentSpawnParentClaimV1>,
    #[serde(default)]
    send_delivery: Option<AgentSpawnSendDeliveryV1>,
    notify_batch_ms: Option<i64>,
    #[serde(default)]
    agent_name_supplied: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConversationFork {
    source_conversation_ref: String,
}

fn fork_conversation_id() -> Result<String, String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "agent_spawn_entropy_unavailable".to_string())?;
    // RFC 9562 version 4 and variant 10.
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = format!("{:032x}", u128::from_be_bytes(bytes));
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// The interface a workflow agent step asks for, where no app states a
/// preference. Where this host carries the provider's native integration the
/// step keeps the terminal, as it always has next to the Dure app. Where a
/// native launch would be refused for that missing integration the interface
/// stays unpinned, so a provider with a chat runtime starts there, as a
/// headless `dure run` does (#348); a provider without one is still refused
/// with the same reason. Schedule occurrences no longer ask: they follow the
/// app's Chat default for new agents (#552). A replay returns its persisted
/// plan whatever this answers now, because the preference is not part of the
/// idempotency comparison.
pub(crate) fn unattended_interaction_preference(
    providers: &AgentProviderRegistry,
    provider_id: &ProviderIdV1,
) -> Option<AgentSpawnInteractionPreferenceV1> {
    // The plain tuple leaves the integration as the only host-dependent check.
    let integration_missing = matches!(
        providers.launch_plan(provider_id, &ProviderPermissionModeV1::Default, None, None, None),
        Err(error) if error.code.as_str()
            == crate::provider_extension::PROVIDER_RUNTIME_INTEGRATION_UNAVAILABLE
    );
    (!integration_missing).then_some(AgentSpawnInteractionPreferenceV1::NativeCli)
}

// A test can close a provider between a successful request and its replay.
#[cfg(test)]
tokio::task_local! {
    pub(crate) static CLOSED_PROVIDER: &'static str;
}

/// Refuse before resolving logins or recording a plan. Saved identities and
/// completed receipts are still valid after their provider closes.
pub(crate) fn require_active_provider(provider: &str) -> Result<(), BackendDispatchError> {
    let message = dure_provider_adapter::provider_shutdown_message(provider);
    #[cfg(test)]
    let message = message.or_else(|| {
        CLOSED_PROVIDER
            .try_with(|id| *id == provider)
            .unwrap_or(false)
            .then_some("Provider closed during test")
    });
    if let Some(message) = message {
        return Err(
            BackendDispatchError::terminal("agent_spawn_provider_unavailable")
                .with_message(message)
                .with_details(
                    json!({"providerId": provider, "reasonCode": "provider_service_ended"}),
                ),
        );
    }
    Ok(())
}

pub(crate) fn service_ended(error: &BackendDispatchError) -> bool {
    error.code == "agent_spawn_provider_unavailable"
        && error
            .details
            .as_ref()
            .is_some_and(|details| details["reasonCode"] == "provider_service_ended")
}

/// Whether a preview refusal already carries a structured code, message, and
/// disposition and should be returned directly instead of re-parsed through
/// `agent_spawn_preview_failure`.
pub(super) fn is_structured_refusal(error: &BackendDispatchError) -> bool {
    error.details.is_some()
        || matches!(
            error.code.as_str(),
            dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1
                | dure_app::PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1
                | dure_app::PROJECT_ACCOUNTS_UNREADABLE_CODE_V1
                | "agent_manager_chain_too_long"
        )
}

pub(super) async fn preview_agent_spawn(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    body: &Value,
) -> Result<Value, BackendDispatchError> {
    preview_agent_spawn_at(state, authority, body, None).await
}

pub(crate) async fn preview_agent_spawn_at(
    state: &ServiceState,
    authority: &BackendRequestAuthority,
    body: &Value,
    resolved: Option<(
        &project_catalog::ProjectAuthority,
        agent_spawn_api::StartIdentity<'_>,
        bool,
    )>,
) -> Result<Value, BackendDispatchError> {
    let mut incoming: AgentSpawnPreviewBody = serde_json::from_value(body.clone())
        .map_err(|_| "agent_spawn_request_invalid".to_string())?;
    if body.get("workLevel").is_some()
        && (resolved.is_none()
            || incoming.provider_id.as_str() != "auto"
            || body.get("model").is_some()
            || incoming
                .work_level
                .as_ref()
                .is_none_or(|level| !level.valid()))
    {
        return Err("agent_spawn_request_invalid".into());
    }
    let names_account = incoming.execution_profile.is_some();
    let execution_profile = incoming
        .execution_profile
        .take()
        .unwrap_or_else(default_agent_execution_profile);
    if incoming.notify_batch_ms.is_some_and(|ms| {
        !inbox_wake_policy::valid(ms)
            || incoming.interaction_preference != Some(AgentSpawnInteractionPreferenceV1::NativeCli)
    }) {
        return Err("agent_spawn_request_invalid".into());
    }
    if incoming.schema_version != AGENT_SPAWN_SCHEMA_VERSION_V1
        || incoming.project_id.is_some() == incoming.project_path.is_some()
        || incoming
            .project_id
            .as_ref()
            .is_some_and(|project_id| !valid_project_id(project_id.as_str()))
        || incoming
            .project_path
            .as_deref()
            .is_some_and(|path| !valid_project_path(path))
        || (incoming.parent_claim.is_some()
            && (incoming.parent.is_some() || incoming.parent_agent.is_some()))
        || (incoming.include_start_folder && resolved.is_some())
    {
        return Err("agent_spawn_request_invalid".into());
    }
    if body.get("providerConversationFork").is_some()
        && (incoming.provider_conversation_fork.is_none()
            || resolved.is_some()
            || incoming.provider_conversation_ref.as_option().is_some()
            || !matches!(
                incoming.worktree,
                AgentSpawnPreviewWorktree::Dedicated { .. }
            )
            || incoming.interaction_preference
                != Some(AgentSpawnInteractionPreferenceV1::NativeCli))
    {
        return Err("agent_spawn_request_invalid".into());
    }
    if let Some(claim) = &incoming.parent_claim {
        claim.validate()?;
    }
    let cloud = matches!(incoming.worktree, AgentSpawnPreviewWorktree::Cloud { .. });
    if incoming.account_choice.is_some()
        && (resolved.is_none()
            || !matches!(
                execution_profile,
                AgentExecutionProfileV1::ProviderDefault
                    | AgentExecutionProfileV1::CredentialReference {
                        credential_generation: Some(_),
                        ..
                    }
            ))
    {
        return Err("agent_spawn_request_invalid".into());
    }
    if let AgentSpawnPreviewWorktree::Cloud { environment_id } = &incoming.worktree {
        if incoming.provider_conversation_ref.as_option().is_some()
            || incoming.setup_command.is_some()
            || incoming.permission_override.is_some()
            || incoming.model.is_some()
            || incoming.effort.is_some()
            || incoming.interaction_preference.is_some()
            || incoming.prompt_digest.is_none()
            || incoming.send_delivery.is_some()
        {
            return Err("agent_spawn_request_invalid".into());
        }
        crate::managed_structured_runtime::cloud::validate(
            &incoming.provider_id,
            environment_id.as_deref(),
        )?;
        if incoming.provider_id.as_str() == "antigravity"
            && !matches!(
                &execution_profile,
                AgentExecutionProfileV1::CredentialReference {
                    credential_generation: Some(_),
                    ..
                }
            )
        {
            return Err("cloud_remote_login".into());
        }
    }
    let catalog = projects_catalog_before_effects(state).await?;
    let project = resolved
        .map(|(project, _, _)| project.clone())
        .or_else(|| {
            incoming.project_path.as_deref().map_or_else(
                || {
                    incoming
                        .project_id
                        .as_ref()
                        .and_then(|project_id| catalog.project(project_id.as_str()))
                },
                |path| catalog.project_for_path(path),
            )
        })
        .ok_or_else(|| "agent_spawn_project_not_found".to_string())?;
    if resolved.is_none_or(|(_, _, exists)| exists) {
        project_catalog::validate_project_root(&project).map_err(str::to_string)?;
    }
    let presentation_project = incoming
        .include_presentation_project
        .then(|| {
            let projection = project.projection();
            project
                .root()
                .to_str()
                .map(|root| {
                    json!({
                        "projectId": projection.id,
                        "rootId": projection.root_id,
                        "repositoryId": projection.repository_id,
                        "root": root,
                    })
                })
                .ok_or_else(|| "agent_spawn_project_path_invalid".to_string())
        })
        .transpose()?;
    let service_resolved_base = matches!(
        &incoming.worktree,
        AgentSpawnPreviewWorktree::Dedicated {
            base_commit_sha: None,
            ..
        }
    );
    let source_agent_id = match &incoming.worktree {
        AgentSpawnPreviewWorktree::ExistingWorkspace {
            source_agent_id, ..
        } => Some(source_agent_id.clone()),
        _ => None,
    };
    let _source_guard = match source_agent_id.as_ref() {
        Some(source_agent_id) => Some(state.agent_operations.acquire(source_agent_id).await),
        None => None,
    };
    let worktree = normalize_agent_spawn_worktree(
        state,
        &project,
        &incoming.idempotency_key,
        incoming.worktree,
    )
    .await?;
    let existing = state
        .store
        .agent_spawn_receipt_by_idempotency_key(&incoming.idempotency_key)
        .await
        .map_err(agent_spawn_support::store_error)?;
    let provider_conversation_fork = if let Some(fork) = incoming.provider_conversation_fork {
        let source = fork.source_conversation_ref;
        AgentProviderConversationPlanV1::resume(&source)
            .map_err(|_| "conversation_resume_identity_invalid".to_string())?;
        let takes_id =
            dure_provider_adapter::native_provider_fork_takes_id(&incoming.provider_id, &source)
                .map_err(|error| error.as_str().to_string())?;
        let conversation_ref = if let Some(receipt) = &existing {
            receipt
                .plan
                .request
                .provider_conversation_fork
                .as_ref()
                .and_then(|fork| fork.conversation_ref.clone())
        } else {
            takes_id.then(fork_conversation_id).transpose()?
        };
        Some(dure_app::AgentSpawnConversationForkV1 {
            source_conversation_ref: source,
            conversation_ref,
        })
    } else {
        None
    };
    let ParentFields {
        parent,
        parent_agent,
    } = match &incoming.parent_claim {
        Some(claim) => {
            agent_spawn_parent_claim::for_preview(state, claim, existing.as_ref()).await?
        }
        None => ParentFields {
            parent: incoming.parent,
            parent_agent: incoming.parent_agent,
        },
    };
    let mut request = AgentSpawnPreviewIntentV1 {
        schema_version: incoming.schema_version,
        idempotency_key: incoming.idempotency_key,
        project_id: ProjectIdV1::new(project.projection().id.clone())
            .map_err(|_| "agent_spawn_request_invalid".to_string())?,
        provider_id: incoming.provider_id,
        execution_profile,
        agent_name: incoming.agent_name,
        worktree,
        provider_conversation_fork,
        provider_conversation_ref: incoming.provider_conversation_ref,
        permission_override: incoming.permission_override,
        prompt_digest: incoming.prompt_digest,
        setup_command: incoming.setup_command,
        model: incoming.model,
        effort: incoming.effort,
        interaction_preference: incoming.interaction_preference,
        parent,
        parent_agent,
        parent_client: incoming.parent_client,
        send_delivery: incoming.send_delivery,
        agent_name_supplied: incoming.agent_name_supplied,
    };
    let crate::project_accounts::StartAccountSet {
        set: effective_set,
        cross_project_helper,
    } = if existing.is_none() {
        crate::project_accounts::effective_set_for_start(
            state,
            &request.project_id,
            request.parent_agent.as_ref(),
            request.parent.as_ref(),
        )
        .await?
    } else {
        crate::project_accounts::StartAccountSet::default()
    };
    let (provider_notice, work) = if request.provider_id.as_str() == "auto" {
        if resolved.is_none() {
            return Err("agent_spawn_request_invalid".into());
        }
        let (notice, work) = provider::choose(
            state,
            &mut request,
            existing.as_ref(),
            &effective_set,
            incoming.work_level,
        )
        .await?;
        (Some(notice), work)
    } else {
        (None, None)
    };
    let may_change_account = incoming
        .account_choice
        .is_some_and(account::Choice::may_change);
    let mut preselected_notice = None;
    if existing.is_none() {
        require_active_provider(request.provider_id.as_str())?;
    }
    if existing.is_none() && effective_set.needs_check() {
        let now = now_ms().map_err(|_| "agent_spawn_clock_unavailable".to_string())?;
        if !may_change_account {
            crate::project_accounts::check_account_start(
                state,
                &effective_set,
                &request.provider_id,
                &request.execution_profile,
                now,
                cross_project_helper,
            )
            .await?;
        } else if crate::project_accounts::check_account_start(
            state,
            &effective_set,
            &request.provider_id,
            &request.execution_profile,
            now,
            cross_project_helper,
        )
        .await
        .is_err()
        {
            // When the caller's initial login is outside the project's set,
            // choose an allowed login first so resolving/checking the old
            // disallowed login never blocks automatic selection.
            if let Some(choice) = incoming.account_choice {
                preselected_notice = match account::choose(
                    state,
                    &mut request,
                    account::Selection {
                        choice,
                        names_account,
                        source_blocked: false,
                    },
                    existing.as_ref(),
                    project.root(),
                    &effective_set,
                )
                .await
                {
                    account::Chosen::Notice(notice) => Some(notice),
                    account::Chosen::Unchanged { .. } => None,
                };
            }
            crate::project_accounts::check_account_start(
                state,
                &effective_set,
                &request.provider_id,
                &request.execution_profile,
                now,
                cross_project_helper,
            )
            .await?;
        }
    }
    let credential = state
        .credential_profiles
        .resolve_with_detail(
            &request.provider_id,
            &request.execution_profile,
            provider_credential_profile::AccountLookup::Registered,
        )
        .await
        .map_err(|failure| account_refusal(failure.spawn_preparation_error()))?;
    if existing.is_none()
        && request.setup_command.is_some()
        && hebbian_bounded_process::command_shell::resolve(project.root(), "/bin/sh").is_none()
    {
        return Err(SETUP_NEEDS_GIT_FOR_WINDOWS.into());
    }
    if cloud && existing.is_none() {
        state
            .structured_runtimes
            .resolve(&request.provider_id)
            .ok_or_else(|| "cloud_runtime_unsupported".to_owned())?
            .cloud_preflight()
            .await
            .map_err(|e| e.code)?;
        if request.provider_id.as_str() == "claude" {
            use crate::claude_structured_runtime::cloud;
            if !state.folder_questions.asks(state, &request).await {
                let directory = credential.as_ref().map(|profile| profile.directory());
                cloud::trusted(project.root(), directory)
                    .await
                    .map_err(|error| error.code)?;
            }
            cloud::checkout(project.root())
                .await
                .map_err(|error| error.code)?;
        }
    }
    if !cloud
        && !state
            .runtime_adapters
            .contains_runtime_kind(&agent_spawn_api::runtime_kind_id())
    {
        return Err("agent_spawn_runtime_unavailable".into());
    }
    workspace_git::validate_preview_policy(project.root(), &request.worktree, existing.is_none())
        .await?;
    let source_check_deferred = !cloud
        && existing.is_none()
        && provider_notice.is_none()
        && incoming.account_choice == Some(account::Choice::Automatic);
    let source_blocked_failure = if !cloud && existing.is_none() && provider_notice.is_none() {
        match state
            .credential_profiles
            .check_launch_links(&request.provider_id, &request.execution_profile)
            .await
        {
            Ok(()) => {
                confirm_chat_login(state, &request).await?;
                None
            }
            Err(failure)
                if source_check_deferred
                    && crate::runtime_login_failures::is_own_entries_check(
                        failure.detail.as_deref(),
                    ) =>
            {
                Some(failure)
            }
            Err(failure) => {
                return Err(Box::pin(occupied_spawn_refusal(
                    state,
                    &request,
                    project.root(),
                    failure,
                ))
                .await);
            }
        }
    } else {
        None
    };
    let original_profile = request.execution_profile.clone();
    let (account_notice, fallback_alternative) = if cloud
        && existing.is_none()
        && request.provider_id.as_str() == "codex"
        && let now = now_ms().map_err(|_| "agent_spawn_clock_unavailable")?
        && state
            .store
            .codex_cloud_task_limited(&request.execution_profile, now)
            .await
            .map_err(agent_spawn_support::store_error)?
    {
        (
            Some(
                account::after_task_limit(
                    state,
                    &mut request,
                    incoming.account_choice,
                    now,
                    project.root(),
                )
                .await?,
            ),
            None,
        )
    } else {
        match incoming.account_choice {
            Some(choice) if preselected_notice.is_none() || source_blocked_failure.is_some() => {
                match account::choose(
                    state,
                    &mut request,
                    account::Selection {
                        choice,
                        names_account,
                        source_blocked: source_blocked_failure.is_some(),
                    },
                    existing.as_ref(),
                    project.root(),
                    &effective_set,
                )
                .await
                {
                    account::Chosen::Notice(notice) => (Some(notice), None),
                    account::Chosen::Unchanged { alternative } => (None, alternative),
                }
            }
            _ => (preselected_notice, None),
        }
    };
    if let Some(failure) = source_blocked_failure {
        if request.execution_profile == original_profile {
            return Err(occupied_spawn_refusal_with_alternative(
                &original_profile,
                failure,
                fallback_alternative,
            ));
        }
        // `choose` switched off the occupied source folder. Verify the chosen
        // login before journaling anything; if a simultaneous race makes the
        // target unusable, refuse with the source's original occupied-folder
        // failure rather than attributing another account's failure to it.
        if state
            .credential_profiles
            .check_launch_links(&request.provider_id, &request.execution_profile)
            .await
            .is_err()
            || confirm_chat_login(state, &request).await.is_err()
        {
            return Err(occupied_spawn_refusal_with_alternative(
                &original_profile,
                failure,
                None,
            ));
        }
    }
    let source = request
        .provider_conversation_fork
        .as_ref()
        .map(|fork| fork.source_conversation_ref.as_str())
        .or(request.provider_conversation_ref.as_option());
    if existing.is_none() && (effective_set.needs_check() || source.is_some()) {
        let now = now_ms().map_err(|_| "agent_spawn_clock_unavailable".to_string())?;
        if effective_set.needs_check() {
            crate::project_accounts::check_account_start(
                state,
                &effective_set,
                &request.provider_id,
                &request.execution_profile,
                now,
                cross_project_helper,
            )
            .await?;
        }
        crate::project_accounts::check_conversation_resume(
            state,
            &request.project_id,
            &request.provider_id,
            &request.execution_profile,
            source,
            now,
        )
        .await?;
    }
    if !cloud
        && existing.is_none()
        && request.prompt_digest.is_some()
        && !agent_spawn_api::starts_as_chat(&state.agent_providers, &request)
        && state
            .credential_profiles
            .first_setup_open(&request.provider_id, &request.execution_profile)
            .await
    {
        return Err(provider_credential_profile::FIRST_SETUP_OPEN.into());
    }
    if existing.is_none()
        && request.provider_id.as_str() == "claude"
        && let Some(fork) = &request.provider_conversation_fork
        && conversation_folder::fork_source_missing(
            &request.provider_id,
            credential.as_ref(),
            &fork.source_conversation_ref,
        )
        .await
    {
        return Err("conversation_resume_identity_invalid".into());
    }
    let start_folder = if !cloud && existing.is_none() && resolved.is_none() {
        conversation_folder::for_start(state, &request, project.root()).await
    } else {
        None
    };
    let recorded_at_ms = now_ms().map_err(|_| "agent_spawn_clock_unavailable".to_string())?;
    let receipt = if let Some((_, start, _)) = resolved {
        agent_spawn_api::preview_for_start(
            &state.store,
            state.agent_providers.as_ref(),
            authority,
            project.projection().clone(),
            request,
            recorded_at_ms,
            (start, service_resolved_base, work.as_ref()),
        )
        .await?
    } else if service_resolved_base {
        agent_spawn_api::preview_with_service_resolved_base(
            &state.store,
            state.agent_providers.as_ref(),
            &authority.backend_id,
            &authority.generation,
            project.projection().clone(),
            request,
            recorded_at_ms,
        )
        .await?
    } else {
        agent_spawn_api::preview_with_start_folder(
            &state.store,
            state.agent_providers.as_ref(),
            &authority.backend_id,
            &authority.generation,
            project.projection().clone(),
            request,
            recorded_at_ms,
            start_folder.as_deref(),
        )
        .await?
    };
    // A replay of an old launch must never change a running agent's policy.
    if let Some(ms) = incoming.notify_batch_ms {
        if existing.is_none()
            && receipt.created_at_ms == recorded_at_ms
            && receipt.completed.is_empty()
        {
            state
                .store
                .put_wake_batch(&receipt.plan.agent_id, Some(ms))
                .await
                .map_err(agent_spawn_support::store_error)?;
        } else if state
            .store
            .wake_batch(&receipt.plan.agent_id)
            .await
            .map_err(agent_spawn_support::store_error)?
            != Some(ms)
        {
            return Err("agent_spawn_request_invalid".into());
        }
    }
    // A replay cannot change how the original account was chosen.
    if !cloud
        && incoming
            .account_choice
            .is_some_and(account::Choice::may_change)
        && existing.is_none()
        && receipt.created_at_ms == recorded_at_ms
        && !receipt.plan.request.resumes_on_chosen_account()
    {
        state.limit_moves.remember(
            &receipt.plan.agent_id,
            &receipt.plan.request.execution_profile,
        );
    }
    let persisted_start_folder = if incoming.include_start_folder {
        Some(
            state
                .store
                .agent_spawn_start_folder(&receipt.plan.operation_id)
                .await
                .map_err(agent_spawn_support::store_error)?,
        )
    } else {
        None
    };
    let mut response = json!({ "schemaVersion": 1, "receipt": receipt });
    if let Some(notice) = provider_notice {
        response["providerNotice"] = notice;
    }
    if let Some(notice) = account_notice {
        response["accountNotice"] = json!(notice);
    }
    if let Some(project) = presentation_project {
        response["presentationProject"] = project;
    }
    if let Some(folder) = persisted_start_folder {
        response["startFolder"] = json!(folder);
    }
    Ok(response)
}

/// How long ordinary preparation waits for a login check. The test
/// stand-in may run on a busy machine. Auto has one shared deadline.
const LOGIN_PROBE: std::time::Duration =
    std::time::Duration::from_millis(if cfg!(test) { 30_000 } else { 1_500 });

/// Refuses a start whose Chat login is unavailable while nothing is recorded:
/// no Run, worktree, conversation or first message is left behind (#3532).
async fn confirm_chat_login(
    state: &ServiceState,
    request: &AgentSpawnPreviewIntentV1,
) -> Result<(), String> {
    // A terminal shows its provider's own sign-in; a Chat can't start without
    // one.
    if !agent_spawn_api::starts_as_chat(&state.agent_providers, request) {
        return Ok(());
    }
    let Some(runtime) = state.structured_runtimes.resolve(&request.provider_id) else {
        return Ok(());
    };
    runtime
        .confirm_login(
            &request.provider_id,
            &request.execution_profile,
            LOGIN_PROBE,
        )
        .await
        .inspect_err(|error| {
            state.credential_profiles.runtime_error(
                &request.provider_id,
                &request.execution_profile,
                error,
            )
        })
        .map(|_| ())
        .map_err(|error| match error.detail {
            Some(detail) => format!("{}: {detail}", error.code),
            None => error.code,
        })
}

/// Converts a launch-link failure into a terminal refusal, attaching the
/// refused registered account (`details.accountId`) and an eligible signed-in
/// alternative (`details.alternative`) when the account folder holds
/// conflicting own entries (#3530, #5218).
async fn occupied_spawn_refusal(
    state: &ServiceState,
    request: &AgentSpawnPreviewIntentV1,
    root: &std::path::Path,
    failure: crate::provider_credential_profile::ProviderCredentialLaunchFailureV1,
) -> BackendDispatchError {
    let own_entries =
        crate::runtime_login_failures::is_own_entries_check(failure.detail.as_deref());
    let alternative = if own_entries {
        account::alternative_for_blocked_folder(state, request, root).await
    } else {
        None
    };
    occupied_spawn_refusal_with_alternative(&request.execution_profile, failure, alternative)
}

pub(crate) fn occupied_spawn_refusal_with_alternative(
    execution_profile: &AgentExecutionProfileV1,
    failure: crate::provider_credential_profile::ProviderCredentialLaunchFailureV1,
    alternative: Option<String>,
) -> BackendDispatchError {
    let mut refused = account_refusal(failure.spawn_preparation_error());
    let mut details = serde_json::Map::new();
    if crate::runtime_login_failures::is_own_entries_check(failure.detail.as_deref())
        && let Some(account_id) = execution_profile.reference_id()
    {
        details.insert("accountId".into(), json!(account_id));
    }
    if let Some(alternative) = alternative {
        details.insert("alternative".into(), json!(alternative));
    }
    if !details.is_empty() {
        refused = refused.with_details(Value::Object(details));
    }
    refused
}

#[test]
fn windows_account_refusal_is_terminal() {
    let check = crate::runtime_login_failures::WINDOWS_ACCOUNT_REFUSAL;
    let refused = account_refusal(check.into());
    assert_eq!(refused.code, "credential_multiple_accounts_unsupported");
    assert_eq!(refused.message, check);
    assert_eq!(refused.disposition, BackendFailureDispositionV1::Terminal);
}

/// A preview's refusal as clients get it. One for the account is final for
/// this request: it can't succeed until the person signs in, clears the
/// account's folder or chooses another account, and nothing waits for that.
pub(super) fn account_refusal(refusal: String) -> BackendDispatchError {
    let refused = BackendDispatchError::from(refusal);
    let message = match refused.code.as_str() {
        provider_credential_profile::MULTIPLE_ACCOUNTS_UNSUPPORTED
        | dure_provider_profile::CHANGEABLE_BY_OTHERS => None,
        "codex_app_server_credential_unavailable" => Some(
            "No one is signed in to Codex on this account, so nothing was started. Sign in to it or \
             choose another account, then try again.",
        ),
        "codex_app_server_credential_stale" => Some(
            "Codex on this computer is using a different sign-in than this account's, so nothing was \
             started. Choose another account or sign in to this one again, then try again.",
        ),
        code if [
            "credential_overlay_",
            "provider_account_login_",
            "managed_provider_credential_",
        ]
        .iter()
        .any(|check| code.starts_with(check)) =>
        {
            None
        }
        _ => return refused,
    };
    let mut refused = refused.with_disposition(BackendFailureDispositionV1::Terminal);
    // New shows this message as it is, so the code doesn't stand before it.
    if refused.code == dure_provider_profile::CHANGEABLE_BY_OTHERS
        && let Some((_, said)) = refused.message.split_once(": ")
    {
        refused.message = said.to_owned();
    }
    match message {
        Some(message) => refused.with_message(message),
        None => refused,
    }
}
