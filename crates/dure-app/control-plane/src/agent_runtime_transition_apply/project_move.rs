//! Project moves use the runtime transition journal, including its restart and
//! repair boundaries. A live source requires the exact observed idle fence;
//! checkout claims remain owned by the Agent, on the selected backend.
pub(crate) mod background;

use super::*;
use crate::backend_log::event::{MoveProbe, ProbeFailure};
use crate::provider_executable::{MoveVersion, VERSION_UNSUPPORTED};
use dure_app::{
    AgentRecoveryStore as _, AgentRuntimeWorkspaceMoveV1, ProjectIdV1, ProjectRecordV1,
    WorkspaceIdV1, WorkspaceRecordV1,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ProjectMoveOverrideKind {
    AccountNotAllowed,
    Widens,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PreviewBody {
    schema_version: u16,
    agent_id: AgentIdV1,
    project_id: ProjectIdV1,
    idempotency_key: String,
    #[serde(default)]
    project_accounts_override: Option<crate::project_accounts::ProjectAccountsManualMoveOverrideV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ApplyBody {
    schema_version: u16,
    plan: AgentRuntimeTransitionIntentV1,
    confirm_restart: bool,
    #[serde(default)]
    project_accounts_override: Option<crate::project_accounts::ProjectAccountsManualMoveOverrideV1>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AvailabilityBody {
    schema_version: u16,
    agent_id: AgentIdV1,
}

/// Why any move of this Agent would be refused, whatever its destination, so
/// a client need not offer one (#3893). It only describes: it waits for no
/// operation on the Agent, and the preview checks everything again. An Agent
/// whose runtime is changing has no answer here, as its move may need repair.
pub(crate) async fn availability(
    state: &ServiceState,
    body: AvailabilityBody,
) -> Result<serde_json::Value, crate::BackendDispatchError> {
    if body.schema_version != 1 {
        return Err("agent_project_move_request_invalid".into());
    }
    // A restart holds the Agent before it records anything.
    let changing = state.agent_operations.in_use(&body.agent_id);
    let observed = crate::agent_runtime_projection::read_from(&state.store, &body.agent_id).await?;
    let refusal = match observed.into_explicit_successor_source() {
        Ok(source)
            if !changing
                && source.selection.interaction_profile == AgentInteractionProfileV1::NativeCli =>
        {
            match native_version_range(state, &source.selection.provider_id)? {
                Some(range) => range.recent_refusal().await,
                None => None,
            }
        }
        _ => None,
    };
    Ok(serde_json::json!({"schemaVersion": 1, "refusal": refusal}))
}

pub(crate) async fn preview(
    state: &ServiceState,
    body: PreviewBody,
) -> Result<serde_json::Value, crate::BackendDispatchError> {
    if body.schema_version != 1 || !valid_token(&body.idempotency_key) {
        return Err("agent_project_move_request_invalid".into());
    }
    let _guard = state.agent_operations.acquire(&body.agent_id).await;
    let (plan, _) = plan(
        state,
        &body.agent_id,
        &body.project_id,
        &body.idempotency_key,
        now_ms().map_err(|_| "agent_project_move_clock_unavailable".to_string())?,
        body.project_accounts_override.as_ref(),
    )
    .await?;
    Ok(serde_json::json!({"schemaVersion": 1, "plan": plan, "requiresRestartConfirmation": true}))
}

pub(crate) async fn apply(
    state: &ServiceState,
    body: ApplyBody,
) -> Result<serde_json::Value, crate::BackendDispatchError> {
    if body.schema_version != 1 || !body.confirm_restart || body.plan.workspace_move.is_none() {
        return Err("agent_project_move_confirmation_required".into());
    }
    let _guard = state
        .agent_operations
        .acquire(&body.plan.source.agent_id)
        .await;
    body.plan.validate().map_err(store_error)?;
    let (transition, prepared, override_kind) = if let Some(existing) = state
        .store
        .agent_runtime_transition(&body.plan.operation_id)
        .await
        .map_err(store_error)?
    {
        if existing.intent != body.plan {
            return Err("agent_project_move_idempotency_conflict".into());
        }
        (existing, None, None)
    } else {
        // A source changed since its preview (an account switch, a resume)
        // is no longer the plan's, and only a new preview describes it: its
        // re-plan would fail the intent's own check as an invalid request
        // (#2662).
        if state
            .store
            .agent_runtime_selection(&body.plan.source.agent_id)
            .await
            .map_err(store_error)?
            .is_some_and(|selection| selection != body.plan.source)
        {
            return Err("agent_project_move_preview_stale".into());
        }
        let movement = body.plan.workspace_move.as_ref().unwrap();
        let (current, override_kind) = plan(
            state,
            &body.plan.source.agent_id,
            &movement.target_project.project_id,
            &body.plan.idempotency_key,
            body.plan.requested_at_ms,
            body.project_accounts_override.as_ref(),
        )
        .await?;
        if current != body.plan {
            return Err("agent_project_move_preview_stale".into());
        }
        // The plan only resolved the agent's login. Its launch also prepares
        // the account folder, and a refusal there after admission left the
        // move admitted, for recovery to finish once the login worked. So the
        // login is prepared, as the drive uses it, before anything is
        // journaled (#2662). Its refusal keeps the registry's code and names
        // the check of the account's folder that failed, as a switch's does.
        let prepared = state
            .credential_profiles
            .prepare_for_launch_with_detail(
                &body.plan.source.provider_id,
                &body.plan.target_execution_profile,
            )
            .await
            .map_err(crate::BackendDispatchError::from)?;
        if let Some(kind) = override_kind {
            let target = dure_provider_profile::ManualMovePermitTargetV1::Project {
                project_id: movement.target_project.project_id.clone(),
            };
            if !crate::project_accounts::verify_manual_move_override(
                state,
                &body.plan.source.agent_id,
                &target,
                body.project_accounts_override.as_ref(),
                true,
            )
            .await?
            {
                let code = match kind {
                    ProjectMoveOverrideKind::AccountNotAllowed => {
                        dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1
                    }
                    ProjectMoveOverrideKind::Widens => {
                        dure_app::PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1
                    }
                };
                return Err(crate::BackendDispatchError::terminal(code));
            }
        }
        // Retain legacy checkout ownership through the shared lifecycle owner
        // before stopping. A retry resolves the same normalized Agent claim.
        crate::agent_runtime_checkout::ensure(
            state,
            &body.plan.source,
            &body.plan.source_authority,
        )
        .await?;
        let admitted = state
            .store
            .admit_agent_runtime_transition(&body.plan)
            .await
            .map_err(store_error)?;
        (admitted, Some(prepared), override_kind)
    };
    let cause = Some(dure_app::AgentStartCauseV1::Request);
    let outcome = drive_prepared(state, transition, prepared, cause).await?;
    if let TransitionDriveOutcome::SourceRetained(RetainedReason {
        code: Some(reason), ..
    }) = &outcome
        && background::keeps_source(reason)
    {
        // It changed since the preview, and a new one says how to go on.
        return Err("agent_project_move_preview_stale".into());
    }
    let receipt = drive_outcome(outcome)?;
    // Read the committed relation while the Agent operation lock is still held.
    // A planned destination alone is never proof of the provider's placement.
    let agent = state
        .store
        .agent(&body.plan.source.agent_id)
        .await
        .map_err(store_error)?
        .ok_or("agent_project_move_source_unavailable")?;
    let workspace = state
        .store
        .workspace(&agent.workspace_id)
        .await
        .map_err(store_error)?
        .ok_or("agent_runtime_workspace_unavailable")?;
    if Some(&workspace)
        != body
            .plan
            .workspace_move
            .as_ref()
            .map(|movement| &movement.target_workspace)
    {
        return Err("agent_project_move_target_workspace_mismatch".into());
    }
    if override_kind == Some(ProjectMoveOverrideKind::AccountNotAllowed)
        && let Ok(now) = now_ms()
    {
        let _ = state
            .store
            .put_agent_recovery_pin(&body.plan.source.agent_id, true, now)
            .await;
    }
    Ok(serde_json::json!({"schemaVersion": 1, "receipt": receipt, "workspace": workspace}))
}

async fn plan(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    project_id: &ProjectIdV1,
    key: &str,
    requested_at_ms: i64,
    manual_override: Option<&crate::project_accounts::ProjectAccountsManualMoveOverrideV1>,
) -> Result<
    (
        AgentRuntimeTransitionIntentV1,
        Option<ProjectMoveOverrideKind>,
    ),
    crate::BackendDispatchError,
> {
    if !valid_token(key) {
        return Err("agent_project_move_request_invalid".into());
    }
    let source = crate::agent_runtime_projection::read_locked(state, agent_id)
        .await?
        .into_explicit_successor_source()
        .map_err(|_| "agent_project_move_source_unavailable".to_string())?;
    admission::require_local(state, agent_id).await?;
    let mut own_terminal = None;
    let (source_stop_policy, conversation, source_authority) = match &source.authority {
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            // An unreachable generation cannot grant a new launch.
            let inspection = inspect_native_source(state, &source.selection, authority)
                .await
                .map_err(|error| error.code().to_string())?;
            // Claude doesn't list a terminal that shows its agents instead of
            // the conversation, as the left arrow leaves it.
            own_terminal = inspection.live_provider_process();
            // The moved Agent resumes the conversation its process runs now.
            let (authority, conversation) = converge_native_provider_conversation(
                state,
                &source.selection,
                authority.clone(),
                &inspection,
            )
            .await?;
            let policy = if inspection.is_exited_exact() {
                AgentRuntimeSourceStopPolicyV1::Preserve
            } else {
                let Ok(observed) = inspection.managed_stop_quiescence_fence() else {
                    return Err(source_busy_refusal(
                        state,
                        &source.selection,
                        &inspection,
                        conversation.as_option(),
                    )
                    .await);
                };
                AgentRuntimeSourceStopPolicyV1::PreserveObserved {
                    runtime_revision: observed.runtime_revision(),
                    observed_through_output_seq: observed.observed_through_output_seq(),
                }
            };
            (
                policy,
                conversation,
                AgentRuntimeBindingAuthorityV1::NativeCli { authority },
            )
        }
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            state
                .structured_runtimes
                .resolve(&source.selection.provider_id)
                .ok_or("agent_project_move_structured_unsupported")?
                .workspace_move_availability()
                .map_err(|error| error.code)?;
            refuse_busy_structured_source(state, &source.selection, binding).await?;
            // The exact source binding and idle drain are rechecked under the
            // journal's stop boundary; admission prevents new source input.
            (
                AgentRuntimeSourceStopPolicyV1::Preserve,
                AgentProviderConversationPlanV1::from_option(
                    binding.provider_conversation_ref.clone(),
                )
                .map_err(store_error)?,
                source.authority.clone(),
            )
        }
    };
    if conversation.as_option().is_none() {
        return Err("agent_runtime_provider_conversation_unavailable".into());
    }
    let source_checkout =
        crate::agent_runtime_checkout::resolve(state, &source.selection, &source_authority)
            .await?
            .map(|checkout| {
                if checkout.admission != dure_app::SessionCheckoutAdmissionV1::Open {
                    return Err("agent_project_move_checkout_closing");
                }
                Ok(checkout.binding.retained_by_agent(agent_id))
            })
            .transpose()?;
    let source_agent = state
        .store
        .agent(agent_id)
        .await
        .map_err(store_error)?
        .ok_or("agent_project_move_source_unavailable")?;
    let source_workspace = state
        .store
        .workspace(&source_agent.workspace_id)
        .await
        .map_err(store_error)?
        .ok_or("agent_runtime_workspace_unavailable")?;
    if source_workspace.project_id == *project_id {
        return Err("agent_project_move_already_in_project".into());
    }
    let override_kind = match crate::project_accounts::check_project_move(
        state,
        agent_id,
        &source_workspace.project_id,
        project_id,
        &source.selection.provider_id,
        &source.selection.execution_profile,
        requested_at_ms,
    )
    .await
    {
        Ok(()) => None,
        Err(err)
            if matches!(
                err.code.as_str(),
                dure_app::PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1
                    | dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1
            ) =>
        {
            let kind = if err.code == dure_app::PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1 {
                ProjectMoveOverrideKind::AccountNotAllowed
            } else {
                ProjectMoveOverrideKind::Widens
            };
            let target = dure_provider_profile::ManualMovePermitTargetV1::Project {
                project_id: project_id.clone(),
            };
            if crate::project_accounts::verify_manual_move_override(
                state,
                agent_id,
                &target,
                manual_override,
                false,
            )
            .await?
            {
                Some(kind)
            } else {
                return Err(err);
            }
        }
        Err(err) => return Err(err),
    };
    let catalog = crate::projects_catalog(state).await?;
    let project = catalog
        .project(project_id.as_str())
        .ok_or("agent_project_move_project_not_registered")?;
    crate::project_catalog::validate_project_root(&project).map_err(str::to_owned)?;
    let root = project
        .root()
        .to_str()
        .ok_or("agent_runtime_workspace_unavailable")?
        .to_owned();
    let target_project = match state.store.project(project_id).await.map_err(store_error)? {
        Some(project) if project.root_path == root => project,
        Some(_) => return Err("agent_project_move_project_changed".into()),
        None => ProjectRecordV1 {
            project_id: project_id.clone(),
            root_path: root.clone(),
            display_name: project.projection().display_name.clone(),
            created_at_ms: requested_at_ms,
            updated_at_ms: requested_at_ms,
        },
    };
    let (operation_id, _) = runtime_transition_identity(key)?;
    let target_workspace = WorkspaceRecordV1 {
        workspace_id: WorkspaceIdV1::new(format!("move-{}", operation_id.as_str()))
            .map_err(|_| "agent_project_move_request_invalid")?,
        project_id: project_id.clone(),
        root_path: root,
        base_commit_sha: None,
        created_at_ms: requested_at_ms,
        updated_at_ms: requested_at_ms,
    };
    let selection = source.selection;
    let intent = AgentRuntimeTransitionIntentV1 {
        schema_version: 1,
        operation_id,
        idempotency_key: key.into(),
        source: selection.clone(),
        source_authority,
        source_stop_policy,
        provider_conversation_ref: conversation,
        target_interaction_profile: selection.interaction_profile,
        target_execution_profile: selection.execution_profile.clone(),
        target_launch_selection: None,
        workspace_move: Some(AgentRuntimeWorkspaceMoveV1 {
            source_agent,
            source_workspace,
            source_checkout,
            target_project,
            target_workspace,
            registered_root_id: project.projection().root_id.clone(),
            observed_root_id: crate::project_catalog::observed_project_root_identity(&project)
                .map_err(str::to_owned)?,
            registered_repository_id: project.projection().repository_id.clone(),
        }),
        requested_at_ms,
        pending_scheduled_prompts: None,
        continues_turn_stopped_by: None,
        target_provider_id: None,
    };
    intent.validate().map_err(store_error)?;
    if let Some(proof) = preflight(state, &intent).await? {
        proof.none_runs(own_terminal).await?;
    }
    admission::preflight_transition_target(
        state,
        &selection,
        &selection.provider_id,
        &intent.target_execution_profile,
        AccountLookup::Registered,
        &intent.effective_launch_selection(),
        match selection.interaction_profile {
            AgentInteractionProfileV1::NativeCli => TransitionKind::NativeTarget,
            AgentInteractionProfileV1::StructuredProtocol => TransitionKind::StructuredTarget,
        },
        true,
        &intent.provider_conversation_ref,
    )
    .await?;
    Ok((intent, override_kind))
}

/// The provider's own program and the versions of it a Terminal move works
/// with, or none for a provider whose version doesn't matter. Its launch plan
/// may start through an integration or launch-channel wrapper with another
/// version.
fn native_version_range(
    state: &ServiceState,
    provider_id: &dure_app::ProviderIdV1,
) -> Result<Option<crate::provider_executable::ProviderVersionRange>, String> {
    let Some((minimum, background_from)) =
        dure_provider_adapter::native_provider_project_move_versions(provider_id)
    else {
        return Ok(None);
    };
    let provider = state
        .agent_providers
        .preflight_plan(provider_id)
        .map_err(|error| error.code.as_str().to_owned())?
        .ok_or("agent_runtime_native_profile_unavailable")?;
    Ok(Some(crate::provider_executable::ProviderVersionRange {
        executable: provider.executable,
        minimum,
        background_from,
    }))
}

/// Recheck host-local registration and exact history before each target effect.
/// Never transfer project files or provider history across execution hosts.
/// Answers what the caller must still prove, when the provider can run the
/// conversation in a background session of its own.
pub(super) async fn preflight(
    state: &ServiceState,
    intent: &AgentRuntimeTransitionIntentV1,
) -> Result<Option<background::Proof>, crate::BackendDispatchError> {
    let Some(movement) = &intent.workspace_move else {
        return Ok(None);
    };
    verify_target_project(state, intent).await?;
    // The program that lists its background sessions.
    let mut background = None;
    // Verify the same provider adapter contract before stopping the source.
    // Launch and recovery will consume this shared renderer again.
    if intent.target_interaction_profile == AgentInteractionProfileV1::StructuredProtocol {
        state
            .structured_runtimes
            .resolve(&intent.source.provider_id)
            .ok_or("agent_project_move_structured_unsupported")?
            .workspace_move_availability()
            .map_err(|error| error.code)?;
    } else {
        let launch = intent.effective_launch_selection();
        let permission_mode = intent.effective_permission_mode();
        // The features the launch will carry, so composing its settings is
        // proved before the source stops.
        let provider_defaults = state
            .store
            .provider_launch_defaults()
            .await
            .map_err(|error| error.to_string())?;
        let plan = state
            .agent_providers
            .project_move_session_launch_plan(
                dure_app::AgentProviderSessionLaunchRequestV1 {
                    provider_id: &intent.source.provider_id,
                    permission_mode: &permission_mode,
                    model: launch.model.as_ref(),
                    effort: launch.effort.as_ref(),
                    provider_conversation_fork: None,
                    provider_conversation_ref: intent.provider_conversation_ref.as_option(),
                    conversation_placeholder:
                        hmux_client::MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
                    // Only the launch itself needs the conversation's account.
                    account_moved: false,
                    launch_features: provider_defaults.launch_features(&intent.source.provider_id),
                    names_default_mode: false,
                },
                std::path::Path::new(&movement.target_workspace.root_path),
            )
            .map_err(|error| error.code.as_str().to_owned())?
            .ok_or("agent_runtime_native_profile_unavailable")?;
        if let Some(range) = native_version_range(state, &intent.source.provider_id)?
            && range.require().await? == MoveVersion::Background
        {
            let starts = [Some(&plan.launch.arguments), plan.resume_arguments.as_ref()];
            if !starts
                .into_iter()
                .flatten()
                .all(|one| background::never_opened_by(one))
            {
                return Err(VERSION_UNSUPPORTED.into());
            }
            background = Some(range.executable);
        }
    }
    let credential = state
        .credential_profiles
        .resolve(&intent.source.provider_id, &intent.target_execution_profile)
        .await
        .map_err(|error| error.code().to_owned())?;
    let environment = crate::provider_credential_profile::native_provider_state_environment(
        &intent.source.provider_id,
        credential.as_ref(),
    )
    .map_err(|error| error.code().to_owned())?;
    let folder = crate::provider_credential_profile::provider_state_directory(
        &intent.source.provider_id,
        credential.as_ref(),
    );
    if background.is_some() && folder.is_none() {
        return Err(MoveProbe::WorkerRecord
            .failed(ProbeFailure::MissingFolder)
            .record()
            .into());
    }
    let mut accounts: Vec<_> = folder
        .map(|folder| background::Account {
            environment,
            folder,
        })
        .into_iter()
        .collect();
    if background.is_some() {
        add_left_accounts(state, intent, &mut accounts).await?;
    }
    let home = credential.map(|profile| profile.directory().to_path_buf());
    let provider = intent.source.provider_id.clone();
    let conversation = intent
        .provider_conversation_ref
        .as_option()
        .ok_or("agent_project_move_history_unavailable")?
        .to_owned();
    let looked_up = conversation.clone();
    tokio::task::spawn_blocking(move || {
        dure_provider_profile::transcript::preflight_project_move_history(
            provider.as_str(),
            home,
            &looked_up,
        )
    })
    .await
    .map_err(|_| "agent_project_move_history_unavailable")?
    .map_err(str::to_owned)?;
    Ok(background.map(|executable| background::Proof {
        executable,
        accounts,
        conversation,
        agent_folder: std::path::Path::new(&movement.source_workspace.root_path)
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_owned),
    }))
}

/// Adds the accounts Dure switched the conversation away from, where a
/// background session of it can still run. Only their folders matter, not
/// whether their logins still work. One whose folder is gone has nothing to
/// read, and must not hold every later move back: there the process table
/// alone shows a session.
async fn add_left_accounts(
    state: &ServiceState,
    intent: &AgentRuntimeTransitionIntentV1,
    accounts: &mut Vec<background::Account>,
) -> Result<(), crate::BackendDispatchError> {
    use crate::provider_credential_profile as profiles;

    let provider = &intent.source.provider_id;
    let Some(conversation) = intent.provider_conversation_ref.as_option() else {
        return Ok(());
    };
    let left = state
        .store
        .accounts_conversation_left(provider, conversation)
        .await
        .map_err(store_error)?;
    for profile in left {
        let (environment, folder) = if profile.reference_id().is_none() {
            let folder = profiles::provider_state_directory(provider, None);
            let Some(folder) = folder.filter(|folder| folder.is_dir()) else {
                continue;
            };
            let environment = profiles::native_provider_state_environment(provider, None);
            (environment, folder)
        } else {
            let folder = state.credential_profiles.bound_folder(provider, &profile);
            let Some(folder) = folder.await else {
                continue;
            };
            let environment = profiles::account_folder_environment(provider, &folder);
            (environment, folder)
        };
        let environment = environment.map_err(|error| error.code().to_owned())?;
        if accounts.iter().all(|one| one.folder != folder) {
            accounts.push(background::Account {
                environment,
                folder,
            });
        }
    }
    Ok(())
}

/// Whether a move's target is still the project it was admitted for. This is
/// all a target that already runs needs: that its provider started proves the
/// rest, and an upgrade may take the provider's program away for a moment.
pub(crate) async fn verify_target_project(
    state: &ServiceState,
    intent: &AgentRuntimeTransitionIntentV1,
) -> Result<(), String> {
    let Some(movement) = &intent.workspace_move else {
        return Ok(());
    };
    let catalog = crate::projects_catalog(state).await?;
    let project = catalog
        .project(movement.target_project.project_id.as_str())
        .ok_or("agent_project_move_project_not_registered")?;
    crate::project_catalog::validate_project_root(&project).map_err(str::to_owned)?;
    if project.root().to_str() != Some(movement.target_workspace.root_path.as_str())
        || crate::project_catalog::observed_project_root_identity(&project)?
            != movement.observed_root_id
        || project.projection().root_id != movement.registered_root_id
        || project.projection().repository_id != movement.registered_repository_id
    {
        return Err("agent_project_move_project_changed".into());
    }
    Ok(())
}

/// Rejected targets retain their exact authority and placement across restarts.
pub(super) async fn cleanup_rejected_target(
    state: &ServiceState,
    transition: &AgentRuntimeTransitionRecordV1,
) -> Result<(), String> {
    let Some(movement) = &transition.intent.workspace_move else {
        return Ok(());
    };
    match &transition.replacement_authority {
        Some(AgentRuntimeReplacementAuthorityV1(
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. },
        )) => {
            if transition.replacement_workspace.as_ref() != Some(&movement.target_workspace) {
                return Err("agent_project_move_target_workspace_mismatch".into());
            }
            state
                .structured_runtimes
                .resolve(&transition.intent.source.provider_id)
                .ok_or("agent_project_move_structured_unsupported")?
                .quiesce_workspace_target(transition)
                .await
                .map_err(|error| error.code)
        }
        _ => native::cleanup_rejected_workspace_target(state, transition).await,
    }
}
