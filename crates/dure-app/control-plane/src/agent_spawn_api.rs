use dure_app::{
    AGENT_SPAWN_SCHEMA_VERSION_V1, AgentIdV1, AgentProviderOperationErrorV1, AgentProviderRegistry,
    AgentProviderStructuredSessionPlanV1, AgentProviderStructuredSessionRequestV1, AgentRecordV1,
    AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1, AgentSpawnAuthorityV1,
    AgentSpawnExistingWorkspaceAuthorityV1, AgentSpawnInteractionPreferenceV1,
    AgentSpawnJournalReceiptV1, AgentSpawnJournalStore, AgentSpawnLaunchPlanV1,
    AgentSpawnPlanIntentDraftV1, AgentSpawnPreviewIntentV1, AgentSpawnRuntimePlanV1,
    AgentSpawnSourceRuntimeAuthorityV1, AgentSpawnSourceSelectionAuthorityV1, CapabilityIdV1,
    DomainStoreErrorV1, OperationEventIdV1, OperationIdV1, ProjectIdV1, ProviderPermissionModeV1,
    RuntimeKindIdV1, WorkspaceIdV1, WorkspaceRecordV1, validate_agent_spawn_plan_intent_v1,
};
use dure_app_sqlite::{AgentSpawnListing, SqliteDomainStore};
use serde::Deserialize;

pub(crate) mod agent_name;
mod replay;
use replay::reconcile_existing;

use crate::agent_spawn_support::{random_nonce, store_error};
use crate::project_catalog::ProjectProjection;
use crate::pull_requests;

const LOCAL_HMUX_RUNTIME_KIND: &str = "runtime.hmux";
pub(crate) const PROVIDER_PREFLIGHT_FAILED: &str = "agent_spawn_provider_preflight_failed";
pub(crate) const COMMAND_APPROVAL: &str = "agent_spawn.command_approval.v1";

/// A requested restart can bypass spawn preview. Resolve the same installation
/// before the client asks to stop the existing agent.
pub(crate) async fn command_approval(
    body: &serde_json::Value,
) -> Result<serde_json::Value, crate::BackendDispatchError> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Query {
        schema_version: u16,
        provider_id: dure_app::ProviderIdV1,
    }
    let query: Query = serde_json::from_value(body.clone())
        .map_err(|_| "agent_spawn_request_invalid".to_string())?;
    if query.schema_version != 1
        || !dure_provider_adapter::requires_command_approval_capability(&query.provider_id)
    {
        return Err("agent_spawn_request_invalid".into());
    }
    let available = approval_available(&query.provider_id).await;
    Ok(serde_json::json!({ "schemaVersion": 1, "available": available }))
}

pub(crate) async fn approval_available(provider: &dure_app::ProviderIdV1) -> Option<bool> {
    if dure_provider_adapter::terminal_approval_option(provider.as_str()).is_some() {
        crate::provider_executable::terminal_approval_available(provider).await
    } else {
        Some(true)
    }
}

const RUNTIME_REQUIRED_CAPABILITIES: [&str; 2] = ["provider-launch", "session-create"];

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentSpawnStatusBody {
    pub(crate) schema_version: u16,
    #[serde(default)]
    pub(crate) operation_id: Option<OperationIdV1>,
    #[serde(default)]
    pub(crate) idempotency_key: Option<String>,
    /// Adds what the Run's agent is doing now on the chat runtime, for a
    /// watcher such as `dure wait` (`agent_spawn.conversation_observation.v1`).
    #[serde(default)]
    pub(crate) observe_conversation: bool,
    #[serde(default)]
    pub(crate) include_start: bool,
    /// Adds what became of a first prompt the Host held (`first_prompt`), for
    /// a client that knows it (`agent_spawn.first_prompt.v1`).
    #[serde(default)]
    pub(crate) observe_first_prompt: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AgentSpawnListBody {
    pub(crate) schema_version: u16,
    pub(crate) after: Option<OperationIdV1>,
    pub(crate) selector: Option<String>,
}

/// An ID or a handle, or a name in plain words.
fn valid_selector(value: &str) -> bool {
    valid_token(value) || (value.len() <= 1024 && !dure_app::agent_name_key(value).is_empty())
}

/// One page of Run records, each with the pull requests observed for it,
/// and the repositories whose pull requests are not observed now.
pub(crate) async fn list(
    store: &SqliteDomainStore,
    observations: &pull_requests::PullRequestObservations,
    follows: bool,
    body: AgentSpawnListBody,
) -> Result<serde_json::Value, String> {
    if body.schema_version != 1
        || body
            .selector
            .as_ref()
            .is_some_and(|value| !valid_selector(value))
    {
        return Err("agent_spawn_list_request_invalid".into());
    }
    let listing = body
        .selector
        .as_deref()
        .map_or(AgentSpawnListing::All, AgentSpawnListing::Selected);
    let (receipts, next_cursor) = run_page(store, body.after.as_ref(), listing).await?;
    let mut runs: Vec<_> = receipts.iter().map(run_entry).collect();
    pull_requests::attach_to_runs(store, &receipts, &mut runs).await;
    if follows {
        pull_requests::follow::attach(store, observations, &receipts, &mut runs).await;
    }
    crate::agent_name::attach_to_runs(store, &mut runs).await;
    crate::agent_lifecycle::attach_to_runs(store, &mut runs).await;
    let mut page =
        serde_json::json!({ "schemaVersion": 1, "runs": runs, "nextCursor": next_cursor });
    if let Some(notices) = pull_requests::observation_json(observations) {
        page["pullRequestObservation"] = notices;
    }
    Ok(page)
}

/// One page of at most 64 Run records and the cursor of the next, if any.
pub(crate) async fn run_page(
    store: &SqliteDomainStore,
    after: Option<&OperationIdV1>,
    listing: AgentSpawnListing<'_>,
) -> Result<(Vec<AgentSpawnJournalReceiptV1>, Option<OperationIdV1>), String> {
    let mut receipts = store
        .list_agent_spawn_receipts(after, listing)
        .await
        .map_err(store_error)?;
    let more = receipts.len() > 64;
    receipts.truncate(64);
    let next_cursor = if more {
        receipts.last().map(|r| r.operation_id.clone())
    } else {
        None
    };
    Ok((receipts, next_cursor))
}

/// A Run record as a listing shows it.
pub(crate) fn run_entry(receipt: &AgentSpawnJournalReceiptV1) -> serde_json::Value {
    let mut run = serde_json::json!({
        "operationId": receipt.operation_id,
        "agentId": receipt.plan.agent_id,
        "name": receipt.plan.request.agent_name,
        // Whether clients title the Agent by that name.
        "agentNameSupplied": agent_name::agent_name_supplied(&receipt.plan.request),
        "providerId": receipt.plan.request.provider_id,
        "workspaceId": receipt.plan.workspace_id,
        "projectId": receipt.plan.authority.project_id,
        "launchState": receipt.state,
        "createdAtMs": receipt.created_at_ms,
        "updatedAtMs": receipt.updated_at_ms,
    });
    // The planned terminal Session and the starting agent (its Session, or
    // its Agent when it has none) let a parent find and observe its children
    // from one listing.
    if let AgentSpawnLaunchPlanV1::NativeCli { session_id, .. } = &receipt.plan.launch {
        run["sessionId"] = serde_json::json!(session_id);
    }
    if let Some(parent) = &receipt.plan.request.parent {
        run["parent"] = serde_json::json!(parent);
    }
    if let Some(parent_agent) = &receipt.plan.request.parent_agent {
        run["parentAgent"] = serde_json::json!(parent_agent);
    }
    // How `dure send` reaches the Agent, read before every send.
    if let Some(delivery) = &receipt.plan.request.send_delivery {
        run["sendDelivery"] = serde_json::json!(delivery);
    }
    run
}

#[derive(Clone)]
struct PlanIdentities {
    operation_id: OperationIdV1,
    agent_id: AgentIdV1,
    workspace_id: WorkspaceIdV1,
    session_id: String,
}

#[derive(Clone, Copy)]
enum WorktreeBaseReconciliation {
    Exact,
    ServiceResolved,
}

#[derive(Clone, Copy)]
pub(crate) struct StartIdentity<'a> {
    pub nonce: &'a str,
    pub started_by_agent: bool,
}

struct PreviewInput<'a> {
    backend_id: &'a str,
    backend_generation: &'a str,
    project: ProjectProjection,
    request: AgentSpawnPreviewIntentV1,
    worktree_base_reconciliation: WorktreeBaseReconciliation,
    recorded_at_ms: i64,
    start: Option<StartIdentity<'a>>,
    start_folder: Option<&'a str>,
}

pub(crate) fn runtime_kind_id() -> RuntimeKindIdV1 {
    RuntimeKindIdV1::new(LOCAL_HMUX_RUNTIME_KIND).expect("static runtime kind is valid")
}

pub(crate) fn existing_workspace_authority(
    source_agent: &AgentRecordV1,
    workspace: &WorkspaceRecordV1,
    runtime_selection: &AgentRuntimeSelectionV1,
    runtime_binding: &AgentRuntimeBindingAuthorityV1,
) -> Result<AgentSpawnExistingWorkspaceAuthorityV1, String> {
    source_agent
        .validate()
        .map_err(|_| "agent_spawn_source_authority_mismatch".to_string())?;
    workspace
        .validate()
        .map_err(|_| "agent_spawn_source_authority_mismatch".to_string())?;
    runtime_binding
        .validate_for_selection(runtime_selection)
        .map_err(|_| "agent_spawn_source_authority_mismatch".to_string())?;
    if source_agent.workspace_id != workspace.workspace_id
        || source_agent.agent_id != runtime_selection.agent_id
        || source_agent.provider_id != runtime_selection.provider_id
    {
        return Err("agent_spawn_source_authority_mismatch".into());
    }
    let authority = AgentSpawnExistingWorkspaceAuthorityV1 {
        source_agent_id: source_agent.agent_id.clone(),
        workspace_id: workspace.workspace_id.clone(),
        project_id: workspace.project_id.clone(),
        provider_id: source_agent.provider_id.clone(),
        workspace_root: workspace.root_path.clone(),
        workspace_base_commit_sha: workspace.base_commit_sha.clone(),
        runtime_selection: AgentSpawnSourceSelectionAuthorityV1::from_selection(runtime_selection),
        runtime_binding: AgentSpawnSourceRuntimeAuthorityV1::from_authority(runtime_binding),
    };
    authority
        .validate()
        .map_err(|_| "agent_spawn_source_authority_mismatch".to_string())?;
    Ok(authority)
}

#[cfg(test)]
pub(crate) async fn preview(
    store: &SqliteDomainStore,
    agent_providers: &AgentProviderRegistry,
    backend_id: &str,
    backend_generation: &str,
    project: ProjectProjection,
    request: AgentSpawnPreviewIntentV1,
    recorded_at_ms: i64,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    preview_with_start_folder(
        store,
        agent_providers,
        backend_id,
        backend_generation,
        project,
        request,
        recorded_at_ms,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn preview_with_start_folder(
    store: &SqliteDomainStore,
    agent_providers: &AgentProviderRegistry,
    backend_id: &str,
    backend_generation: &str,
    project: ProjectProjection,
    request: AgentSpawnPreviewIntentV1,
    recorded_at_ms: i64,
    start_folder: Option<&str>,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    preview_inner(
        store,
        agent_providers,
        PreviewInput {
            backend_id,
            backend_generation,
            project,
            request,
            worktree_base_reconciliation: WorktreeBaseReconciliation::Exact,
            recorded_at_ms,
            start: None,
            start_folder,
        },
    )
    .await
}

pub(crate) async fn preview_with_service_resolved_base(
    store: &SqliteDomainStore,
    agent_providers: &AgentProviderRegistry,
    backend_id: &str,
    backend_generation: &str,
    project: ProjectProjection,
    request: AgentSpawnPreviewIntentV1,
    recorded_at_ms: i64,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    preview_inner(
        store,
        agent_providers,
        PreviewInput {
            backend_id,
            backend_generation,
            project,
            request,
            worktree_base_reconciliation: WorktreeBaseReconciliation::ServiceResolved,
            recorded_at_ms,
            start: None,
            start_folder: None,
        },
    )
    .await
}

/// New uses the same journal, with an identity reserved before its owned
/// directory is created. The nonce is deterministic for this backend and key.
pub(crate) async fn preview_for_start(
    store: &SqliteDomainStore,
    agent_providers: &AgentProviderRegistry,
    authority: &crate::BackendRequestAuthority,
    project: ProjectProjection,
    request: AgentSpawnPreviewIntentV1,
    recorded_at_ms: i64,
    identity: (StartIdentity<'_>, bool),
) -> Result<AgentSpawnJournalReceiptV1, String> {
    let (start, service_resolved_base) = identity;
    preview_inner(
        store,
        agent_providers,
        PreviewInput {
            backend_id: &authority.backend_id,
            backend_generation: &authority.generation,
            project,
            request,
            recorded_at_ms,
            start: Some(start),
            worktree_base_reconciliation: if service_resolved_base {
                WorktreeBaseReconciliation::ServiceResolved
            } else {
                WorktreeBaseReconciliation::Exact
            },
            start_folder: None,
        },
    )
    .await
}

async fn preview_inner(
    store: &SqliteDomainStore,
    agent_providers: &AgentProviderRegistry,
    input: PreviewInput<'_>,
) -> Result<AgentSpawnJournalReceiptV1, String> {
    let PreviewInput {
        backend_id,
        backend_generation,
        project,
        request,
        worktree_base_reconciliation,
        recorded_at_ms,
        start,
        start_folder,
    } = input;
    let authority = spawn_authority(backend_id, backend_generation, project)?;
    let runtime = spawn_runtime_plan();

    // Validate the entire caller-owned contract before touching the journal.
    validate_agent_spawn_plan_intent_v1(&build_intent_draft(
        authority.clone(),
        request.clone(),
        PlanIdentities {
            operation_id: OperationIdV1::new("spawn-validation").expect("static ID is valid"),
            agent_id: AgentIdV1::new("agent-validation").expect("static ID is valid"),
            workspace_id: workspace_id_for_policy(
                &request.worktree,
                WorkspaceIdV1::new("workspace-validation").expect("static ID is valid"),
            ),
            session_id: "session-validation".into(),
        },
        runtime.clone(),
    ))
    .map_err(|_| "agent_spawn_plan_invalid".to_string())?;

    if let Some(existing) = store
        .agent_spawn_receipt_by_idempotency_key(&request.idempotency_key)
        .await
        .map_err(store_error)?
    {
        return reconcile_existing(
            existing,
            authority,
            request,
            runtime,
            worktree_base_reconciliation,
        );
    }

    if request.permission_override
        == Some(dure_app::ProviderLaunchPermissionOverrideV1::RequireApprovals)
    {
        let reason = match approval_available(&request.provider_id).await {
            Some(true) => None,
            Some(false) => Some("approval_switch_unavailable"),
            None => Some("approval_check_failed"),
        };
        if let Some(reason) = reason {
            return Err(format!("{PROVIDER_PREFLIGHT_FAILED}:{reason}"));
        }
    }

    let nonce = start.map_or_else(random_nonce, |start| Ok(start.nonce.to_owned()))?;
    let draft = build_intent_draft(
        authority.clone(),
        request.clone(),
        PlanIdentities {
            operation_id: OperationIdV1::new(format!("spawn-{nonce}"))
                .map_err(|_| "agent_spawn_plan_invalid".to_string())?,
            agent_id: AgentIdV1::new(format!("agent-{nonce}"))
                .map_err(|_| "agent_spawn_plan_invalid".to_string())?,
            workspace_id: workspace_id_for_policy(
                &request.worktree,
                WorkspaceIdV1::new(format!("workspace-{nonce}"))
                    .map_err(|_| "agent_spawn_plan_invalid".to_string())?,
            ),
            session_id: format!("session-{nonce}"),
        },
        runtime.clone(),
    );
    let event_id = OperationEventIdV1::new(format!("spawn-event-{nonce}"))
        .map_err(|_| "agent_spawn_plan_invalid".to_string())?;
    // The provider's typed failure names the refused check; the admission
    // rejection the store reports carries only the static spawn code.
    let mut provider_failure = None;
    let appended = store
        .append_agent_spawn_plan_resolving_provider_defaults_with_start_folder(
            draft,
            event_id,
            recorded_at_ms,
            start.is_some_and(|start| start.started_by_agent),
            start_folder,
            |plan| {
                let plan = if plan.request.permission_mode
                    == ProviderPermissionModeV1::SkipPermissions
                    && !dure_provider_adapter::native_provider_launch_overrides(
                        &plan.request.provider_id,
                    )
                    .contains(&dure_app::ProviderLaunchPermissionOverrideV1::BypassApprovals)
                {
                    plan.without_inherited_bypass().map_err(|error| {
                        DomainStoreErrorV1::InvalidRecord {
                            field: "agentSpawnPlan",
                            reason: error.to_string(),
                        }
                    })?
                } else {
                    plan
                };
                if matches!(plan.launch, AgentSpawnLaunchPlanV1::StructuredProtocol) {
                    return Ok(plan);
                }
                match structured_plan(
                    agent_providers,
                    plan.request.interaction_preference,
                    AgentProviderStructuredSessionRequestV1 {
                        provider_id: &plan.request.provider_id,
                        execution_profile: &plan.request.execution_profile,
                        permission_mode: &plan.request.permission_mode,
                        model: plan.request.model.as_ref(),
                        effort: plan.request.effort.as_ref(),
                        has_setup_command: plan.request.setup_command.is_some(),
                        provider_conversation_ref: &plan.request.provider_conversation_ref,
                    },
                ) {
                    Ok(Some(_)) => plan
                        .with_launch(AgentSpawnLaunchPlanV1::StructuredProtocol)
                        .map_err(|_| DomainStoreErrorV1::InvalidRecord {
                            field: "agentSpawnPlan",
                            reason: "structured launch selection is invalid".into(),
                        }),
                    Ok(None) => match agent_providers.launch_plan(
                        &plan.request.provider_id,
                        &plan.request.permission_mode,
                        plan.request.model.as_ref(),
                        plan.request.effort.as_ref(),
                        plan.request.provider_conversation_ref.as_option(),
                    ) {
                        Ok(Some(_)) => Ok(plan),
                        Ok(None) => Err(DomainStoreErrorV1::AgentSpawnPlanAdmissionRejected {
                            code: "agent_spawn_provider_unavailable",
                        }),
                        Err(error) => {
                            provider_failure = Some(error.code);
                            Err(DomainStoreErrorV1::AgentSpawnPlanAdmissionRejected {
                                code: PROVIDER_PREFLIGHT_FAILED,
                            })
                        }
                    },
                    Err(error) => {
                        provider_failure = Some(error.code);
                        Err(DomainStoreErrorV1::AgentSpawnPlanAdmissionRejected {
                            code: PROVIDER_PREFLIGHT_FAILED,
                        })
                    }
                }
            },
        )
        .await;
    match appended {
        Ok(receipt) => Ok(receipt),
        Err(DomainStoreErrorV1::IdempotencyConflict { .. }) => {
            let existing = store
                .agent_spawn_receipt_by_idempotency_key(&request.idempotency_key)
                .await
                .map_err(store_error)?
                .ok_or_else(|| "agent_spawn_idempotency_conflict".to_string())?;
            reconcile_existing(
                existing,
                authority,
                request,
                runtime,
                worktree_base_reconciliation,
            )
        }
        Err(error) => Err(match (error, provider_failure) {
            (DomainStoreErrorV1::AgentSpawnPlanAdmissionRejected { code }, Some(failure)) => {
                format!("{code}:{}", failure.as_str())
            }
            (error, _) => store_error(error),
        }),
    }
}

/// The Chat plan a start gets, or none for a terminal. A caller that pinned
/// the terminal gets one without the provider being asked.
pub(crate) fn structured_plan(
    agent_providers: &AgentProviderRegistry,
    preference: Option<AgentSpawnInteractionPreferenceV1>,
    request: AgentProviderStructuredSessionRequestV1<'_>,
) -> Result<Option<AgentProviderStructuredSessionPlanV1>, AgentProviderOperationErrorV1> {
    if preference == Some(AgentSpawnInteractionPreferenceV1::NativeCli) {
        return Ok(None);
    }
    agent_providers.structured_session_plan(request)
}

/// Whether `request` would start as a Chat. Its permission mode is resolved
/// only when the plan is recorded, and can refuse the plan but never turn a
/// Chat into a terminal.
pub(crate) fn starts_as_chat(
    agent_providers: &AgentProviderRegistry,
    request: &AgentSpawnPreviewIntentV1,
) -> bool {
    matches!(
        structured_plan(
            agent_providers,
            request.interaction_preference,
            AgentProviderStructuredSessionRequestV1 {
                provider_id: &request.provider_id,
                execution_profile: &request.execution_profile,
                permission_mode: &ProviderPermissionModeV1::Default,
                model: request.model.as_ref(),
                effort: request.effort.as_ref(),
                has_setup_command: request.setup_command.is_some(),
                provider_conversation_ref: &request.provider_conversation_ref,
            },
        ),
        Ok(Some(_))
    )
}

/// The provider check named by a preview's `code:reason` preflight refusal.
/// Callers that record only the code keep reading the part before `:`.
pub(crate) fn provider_preflight_reason(error: &str) -> Option<&str> {
    error
        .strip_prefix(PROVIDER_PREFLIGHT_FAILED)?
        .strip_prefix(':')
        .filter(|reason| !reason.is_empty())
}

pub(crate) async fn status(
    store: &SqliteDomainStore,
    body: AgentSpawnStatusBody,
) -> Result<Option<AgentSpawnJournalReceiptV1>, String> {
    if body.schema_version != AGENT_SPAWN_SCHEMA_VERSION_V1
        || body.operation_id.is_some() == body.idempotency_key.is_some()
    {
        return Err("agent_spawn_status_request_invalid".into());
    }
    if let Some(operation_id) = body.operation_id {
        return store
            .agent_spawn_receipt(&operation_id)
            .await
            .map_err(store_error);
    }
    let idempotency_key = body
        .idempotency_key
        .ok_or_else(|| "agent_spawn_status_request_invalid".to_string())?;
    if !valid_token(&idempotency_key) {
        return Err("agent_spawn_status_request_invalid".into());
    }
    store
        .agent_spawn_receipt_by_idempotency_key(&idempotency_key)
        .await
        .map_err(store_error)
}

fn spawn_authority(
    backend_id: &str,
    backend_generation: &str,
    project: ProjectProjection,
) -> Result<AgentSpawnAuthorityV1, String> {
    Ok(AgentSpawnAuthorityV1 {
        backend_id: backend_id.into(),
        backend_generation: backend_generation.into(),
        project_id: ProjectIdV1::new(project.id)
            .map_err(|_| "agent_spawn_project_invalid".to_string())?,
        root_id: project.root_id,
        repository_id: project.repository_id,
    })
}

fn spawn_runtime_plan() -> AgentSpawnRuntimePlanV1 {
    AgentSpawnRuntimePlanV1 {
        runtime_kind_id: runtime_kind_id(),
        required_capabilities: RUNTIME_REQUIRED_CAPABILITIES
            .into_iter()
            .map(|capability| {
                CapabilityIdV1::new(capability).expect("static capability ID is valid")
            })
            .collect(),
    }
}

fn workspace_id_for_policy(
    policy: &dure_app::AgentSpawnWorktreePolicyV1,
    allocated: WorkspaceIdV1,
) -> WorkspaceIdV1 {
    match policy {
        dure_app::AgentSpawnWorktreePolicyV1::ExistingWorkspace { source } => {
            source.workspace_id.clone()
        }
        _ => allocated,
    }
}

fn build_intent_draft(
    authority: AgentSpawnAuthorityV1,
    request: AgentSpawnPreviewIntentV1,
    identities: PlanIdentities,
    runtime: AgentSpawnRuntimePlanV1,
) -> AgentSpawnPlanIntentDraftV1 {
    let launch = match request.worktree {
        dure_app::AgentSpawnWorktreePolicyV1::Cloud { .. } => {
            AgentSpawnLaunchPlanV1::StructuredProtocol
        }
        _ => AgentSpawnLaunchPlanV1::NativeCli {
            session_id: identities.session_id,
            runtime,
        },
    };
    AgentSpawnPlanIntentDraftV1 {
        schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
        operation_id: identities.operation_id,
        authority,
        request,
        agent_id: identities.agent_id,
        workspace_id: identities.workspace_id,
        launch,
    }
}

fn valid_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

#[cfg(test)]
mod tests {
    mod destination_tests;
    use std::collections::BTreeMap;

    use dure_app::{
        AgentExecutionProfileV1, AgentInteractionBindingV1, AgentInteractionProfileV1,
        AgentInteractionSessionIdV1, AgentProviderRuntimeFenceV1, AgentSpawnEffortSelectionV1,
        AgentSpawnModelSelectionV1, AgentSpawnParentAgentV1, AgentSpawnParentV1,
        AgentSpawnPermissionModeV1, AgentSpawnPromptDigestV1, AgentSpawnSendDeliveryV1,
        AgentSpawnWorktreePolicyV1, AgentTimelineEpochV1,
        PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1, ProviderIdV1, ProviderLaunchDefaultV1,
        ProviderLaunchDefaultsPutRequestV1, ProviderLaunchPermissionModeV1,
        ProviderLaunchPermissionOverrideV1, ProviderPermissionModeV1,
    };

    use super::*;

    fn project() -> ProjectProjection {
        ProjectProjection {
            id: "dure".into(),
            display_name: "Dure".into(),
            root_id: "root_0123456789abcdef0123456789abcdef".into(),
            repository_id: "repo_fedcba9876543210fedcba9876543210".into(),
        }
    }

    fn request(agent_name: &str) -> AgentSpawnPreviewIntentV1 {
        AgentSpawnPreviewIntentV1 {
            schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
            idempotency_key: "spawn-request-1".into(),
            project_id: ProjectIdV1::new("dure").unwrap(),
            provider_id: ProviderIdV1::new("codex").unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            agent_name: agent_name.into(),
            worktree: AgentSpawnWorktreePolicyV1::ProjectRoot,
            provider_conversation_ref: Default::default(),
            permission_override: None,
            prompt_digest: Some(AgentSpawnPromptDigestV1::sha256("private prompt")),
            setup_command: None,
            model: None,
            effort: None,
            interaction_preference: None,
            parent: None,
            parent_agent: None,
            parent_client: None,
            send_delivery: None,
            agent_name_supplied: false,
        }
    }

    fn dedicated_request(base_commit_sha: &str, branch: &str) -> AgentSpawnPreviewIntentV1 {
        let mut request = request("codex-1");
        request.worktree = AgentSpawnWorktreePolicyV1::Dedicated {
            base_commit_sha: base_commit_sha.into(),
            branch: branch.into(),
            branch_mode: Default::default(),
            checkout_path: None,
        };
        request
    }

    fn structured_source_authority_fixture() -> (
        AgentRecordV1,
        WorkspaceRecordV1,
        AgentRuntimeSelectionV1,
        AgentInteractionBindingV1,
    ) {
        let agent_id = AgentIdV1::new("agent-source").unwrap();
        let workspace_id = WorkspaceIdV1::new("workspace-source").unwrap();
        let provider_id = ProviderIdV1::new("claude").unwrap();
        (
            AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: workspace_id.clone(),
                provider_id: provider_id.clone(),
                display_name: "Source".into(),
                created_at_ms: 1,
                updated_at_ms: 2,
            },
            WorkspaceRecordV1 {
                workspace_id,
                project_id: ProjectIdV1::new("dure").unwrap(),
                root_path: "/repo/.worktrees/source".into(),
                base_commit_sha: Some("a".repeat(40)),
                created_at_ms: 1,
                updated_at_ms: 2,
            },
            AgentRuntimeSelectionV1 {
                schema_version: 1,
                agent_id: agent_id.clone(),
                provider_id: provider_id.clone(),
                interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                permission_mode: ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                revision: 4,
                selected_by_operation_id: Some(OperationIdV1::new("transition-source").unwrap()),
                updated_at_ms: 2,
            },
            AgentInteractionBindingV1 {
                schema_version: 1,
                interaction_session_id: AgentInteractionSessionIdV1::new("interaction-source")
                    .unwrap(),
                agent_id,
                provider_id,
                execution_profile: AgentExecutionProfileV1::ProviderDefault,
                provider_conversation_ref: Some("conversation-source".into()),
                runtime: AgentProviderRuntimeFenceV1 {
                    runtime_generation: "runtime-source".into(),
                    provider_epoch: "provider-source".into(),
                },
                timeline_epoch: AgentTimelineEpochV1::new("timeline-source").unwrap(),
                binding_revision: 3,
                history_complete: true,
                created_at_ms: 1,
                updated_at_ms: 2,
            },
        )
    }

    #[test]
    fn existing_workspace_authority_ignores_record_clones_renames_and_observation_metadata() {
        let (agent, workspace, selection, binding) = structured_source_authority_fixture();
        let expected = existing_workspace_authority(
            &agent,
            &workspace,
            &selection,
            &AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: binding.clone(),
            },
        )
        .unwrap();
        let mut renamed = agent.clone();
        renamed.display_name = "Renamed".into();
        renamed.updated_at_ms = 9;
        let mut observed_workspace = workspace.clone();
        observed_workspace.updated_at_ms = 9;
        let mut observed_binding = binding;
        observed_binding.history_complete = false;
        observed_binding.updated_at_ms = 9;

        assert_eq!(
            existing_workspace_authority(
                &renamed,
                &observed_workspace,
                &selection,
                &AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                    binding: observed_binding,
                },
            )
            .unwrap(),
            expected
        );
    }

    #[test]
    fn existing_workspace_authority_fences_workspace_selection_and_runtime_identity() {
        let (agent, workspace, selection, binding) = structured_source_authority_fixture();
        let expected = existing_workspace_authority(
            &agent,
            &workspace,
            &selection,
            &AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                binding: binding.clone(),
            },
        )
        .unwrap();

        let mut changed_workspace = workspace.clone();
        changed_workspace.root_path = "/repo/.worktrees/other".into();
        assert_ne!(
            existing_workspace_authority(
                &agent,
                &changed_workspace,
                &selection,
                &AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                    binding: binding.clone(),
                },
            )
            .unwrap(),
            expected
        );

        let mut changed_selection = selection.clone();
        changed_selection.revision += 1;
        assert_ne!(
            existing_workspace_authority(
                &agent,
                &workspace,
                &changed_selection,
                &AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                    binding: binding.clone(),
                },
            )
            .unwrap(),
            expected
        );

        let mut changed_binding = binding;
        changed_binding.runtime.runtime_generation = "runtime-other".into();
        assert_ne!(
            existing_workspace_authority(
                &agent,
                &workspace,
                &selection,
                &AgentRuntimeBindingAuthorityV1::StructuredProtocol {
                    binding: changed_binding,
                },
            )
            .unwrap(),
            expected
        );
    }

    #[tokio::test]
    async fn registered_codex_app_server_makes_default_new_agents_chat_first() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let providers = crate::provider_extension::test_codex_structured_agent_provider_registry();
        let receipt = preview(
            &store,
            &providers,
            "dure-local",
            "generation-1",
            project(),
            request("codex-chat-1"),
            1,
        )
        .await
        .unwrap();
        assert!(matches!(
            receipt.plan.launch,
            AgentSpawnLaunchPlanV1::StructuredProtocol
        ));
    }

    #[tokio::test]
    async fn native_pi_and_kimi_preview_commit_before_any_runtime_effect() {
        let providers = crate::provider_extension::test_local_agent_provider_registry();
        for provider in ["pi", "kimi"] {
            let root = tempfile::tempdir().unwrap();
            let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
                .await
                .unwrap();
            let mut intent = request(&format!("{provider}-native"));
            intent.idempotency_key = format!("spawn-{provider}-native");
            intent.provider_id = ProviderIdV1::new(provider).unwrap();

            let receipt = preview(
                &store,
                &providers,
                "dure-local",
                "generation-1",
                project(),
                intent,
                1,
            )
            .await
            .unwrap();

            assert!(matches!(
                receipt.plan.launch,
                AgentSpawnLaunchPlanV1::NativeCli { .. }
            ));
            assert!(receipt.completed.is_empty());
        }
    }

    #[tokio::test]
    async fn structured_claude_keeps_supported_launch_selections_before_apply_side_effects() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let providers = crate::provider_extension::test_local_agent_provider_registry();
        let mut intent = request("claude-chat-1");
        intent.idempotency_key = "spawn-claude-chat-1".into();
        intent.provider_id = ProviderIdV1::new("claude").unwrap();
        intent.permission_override = Some(ProviderLaunchPermissionOverrideV1::BypassApprovals);
        intent.prompt_digest = None;
        intent.model = Some(AgentSpawnModelSelectionV1::parse("opus").unwrap());
        intent.effort = Some(AgentSpawnEffortSelectionV1::parse("high").unwrap());

        let receipt = preview(
            &store,
            &providers,
            "dure-local",
            "generation-1",
            project(),
            intent,
            1,
        )
        .await
        .unwrap();
        let plan = serde_json::to_value(&receipt.plan).unwrap();

        assert_eq!(
            plan.pointer("/launch/interactionProfile")
                .and_then(serde_json::Value::as_str),
            Some("structured_protocol")
        );
        assert_eq!(
            receipt.plan.request.permission_mode,
            AgentSpawnPermissionModeV1::SkipPermissions
        );
        assert_eq!(
            receipt.plan.request.model.as_ref().unwrap().as_str(),
            "opus"
        );
        assert_eq!(
            receipt.plan.request.effort.as_ref().unwrap().as_str(),
            "high"
        );
        assert!(plan.get("sessionId").is_none());
        assert!(receipt.completed.is_empty());
    }

    #[tokio::test]
    async fn structured_preview_preserves_an_explicit_auto_edit_override() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let providers = crate::provider_extension::test_local_agent_provider_registry();
        let mut intent = request("claude-auto-edit");
        intent.idempotency_key = "spawn-claude-auto-edit".into();
        intent.provider_id = ProviderIdV1::new("claude").unwrap();
        intent.permission_override = Some(ProviderLaunchPermissionOverrideV1::AutoEdit);
        intent.prompt_digest = None;

        let receipt = preview(
            &store,
            &providers,
            "dure-local",
            "generation-1",
            project(),
            intent,
            1,
        )
        .await
        .unwrap();

        assert_eq!(
            receipt.plan.request.permission_mode,
            AgentSpawnPermissionModeV1::AutoEdit
        );
        assert_eq!(
            receipt
                .plan
                .provider_launch_defaults
                .as_ref()
                .and_then(|resolution| resolution.permission_override),
            Some(ProviderLaunchPermissionOverrideV1::AutoEdit)
        );
    }

    #[tokio::test]
    async fn structured_claude_passes_unlisted_effort_tokens_through_the_spawn() {
        // The provider runtime owns which efforts exist and downgrades
        // unsupported levels itself; a shape-valid token the local list never
        // heard of still previews, carrying the token verbatim.
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let providers = crate::provider_extension::test_local_agent_provider_registry();
        let mut intent = request("claude-chat-unlisted-effort");
        intent.idempotency_key = "spawn-claude-chat-unlisted-effort".into();
        intent.provider_id = ProviderIdV1::new("claude").unwrap();
        intent.effort = Some(AgentSpawnEffortSelectionV1::parse("ultra").unwrap());

        let receipt = preview(
            &store,
            &providers,
            "dure-local",
            "generation-1",
            project(),
            intent,
            1,
        )
        .await
        .unwrap();
        assert_eq!(
            receipt.plan.request.effort.as_ref().unwrap().as_str(),
            "ultra"
        );
    }

    struct ReplayFixture {
        store: SqliteDomainStore,
        providers: AgentProviderRegistry,
        _root: tempfile::TempDir,
    }

    impl ReplayFixture {
        async fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
                .await
                .unwrap();
            Self {
                store,
                providers: crate::provider_extension::test_local_agent_provider_registry(),
                _root: root,
            }
        }

        async fn preview(
            &self,
            request: AgentSpawnPreviewIntentV1,
            sequence: i64,
        ) -> Result<AgentSpawnJournalReceiptV1, String> {
            preview(
                &self.store,
                &self.providers,
                "dure-local",
                "generation-1",
                project(),
                request,
                sequence,
            )
            .await
        }

        async fn list(&self, selector: Option<String>) -> serde_json::Value {
            list(
                &self.store,
                &Default::default(),
                false,
                AgentSpawnListBody {
                    schema_version: 1,
                    after: None,
                    selector,
                },
            )
            .await
            .unwrap()
        }
    }

    #[tokio::test]
    async fn concurrent_identical_preview_converges_and_divergence_mutates_nothing() {
        let fixture = ReplayFixture::new().await;
        let first = fixture.preview(request("codex-1"), 1);
        let second = fixture.preview(request("codex-1"), 2);
        let (first, second) = tokio::join!(first, second);
        let first = first.unwrap();
        let second = second.unwrap();
        assert_eq!(first, second);
        assert_eq!(
            first.plan.request.permission_mode,
            AgentSpawnPermissionModeV1::Default
        );
        assert_eq!(
            first
                .plan
                .provider_launch_defaults
                .as_ref()
                .unwrap()
                .revision,
            0
        );

        let successor = preview(
            &fixture.store,
            &fixture.providers,
            "dure-local",
            "generation-2",
            project(),
            request("codex-1"),
            3,
        )
        .await
        .unwrap();
        assert_eq!(successor, first);

        assert_eq!(
            preview(
                &fixture.store,
                &fixture.providers,
                "different-backend",
                "generation-2",
                project(),
                request("codex-1"),
                4,
            )
            .await
            .unwrap_err(),
            "agent_spawn_idempotency_conflict"
        );

        assert_eq!(
            fixture.preview(request("codex-2"), 5).await.unwrap_err(),
            "agent_spawn_idempotency_conflict"
        );
        let stored = status(
            &fixture.store,
            AgentSpawnStatusBody {
                schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
                operation_id: None,
                idempotency_key: Some("spawn-request-1".into()),
                observe_conversation: false,
                observe_first_prompt: false,
                include_start: false,
            },
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(stored, first);
    }

    #[tokio::test]
    async fn a_listed_run_carries_the_pull_requests_observed_for_it() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let providers = crate::provider_extension::test_local_agent_provider_registry();
        let receipt = preview(
            &store,
            &providers,
            "dure-local",
            "generation-1",
            project(),
            request("codex-pr"),
            1,
        )
        .await
        .unwrap();
        let reference = dure_app::PullRequestRefV1 {
            repository: "example/app".into(),
            number: 12,
            url: "https://github.com/example/app/pull/12".into(),
            head_branch: "agent/codex-pr".into(),
        };
        let subject = dure_app::PullRequestEventSubjectV1 {
            agent_id: receipt.plan.agent_id.clone(),
            run: receipt.operation_id.clone(),
        };
        let other = dure_app::PullRequestEventSubjectV1 {
            run: dure_app::OperationIdV1::new("off-page").unwrap(),
            ..subject.clone()
        };
        let event = |kind, number, owner, at| {
            dure_app::PullRequestEventV1::observed(
                kind,
                dure_app::PullRequestRefV1 {
                    number,
                    url: format!("https://github.com/example/app/pull/{number}"),
                    ..reference.clone()
                },
                owner,
                at,
                250,
            )
        };
        use dure_app::PullRequestEventKindV1::{Closed, Opened, Reopened};
        store
            .record_pull_request_events(&[
                // Only the opening or merge puts a pull request on this Run.
                event(Opened, 13, other.clone(), 100),
                event(Closed, 13, subject.clone(), 120),
                event(Reopened, 13, subject.clone(), 140),
                event(Opened, 14, subject.clone(), 100),
                dure_app::PullRequestEventV1::observed_checks(
                    reference.clone(),
                    other.clone(),
                    dure_app::PullRequestChecksV1 {
                        state: dure_app::PullRequestCheckStateV1::Failed,
                        head_commit: "a".repeat(40),
                    },
                    160,
                ),
                event(Closed, 14, other, 120),
                dure_app::PullRequestEventV1::observed(
                    dure_app::PullRequestEventKindV1::Opened,
                    reference.clone(),
                    subject.clone(),
                    100,
                    150,
                ),
                dure_app::PullRequestEventV1::observed(
                    dure_app::PullRequestEventKindV1::Reopened,
                    reference.clone(),
                    subject.clone(),
                    140,
                    150,
                ),
                dure_app::PullRequestEventV1::observed(
                    dure_app::PullRequestEventKindV1::Closed,
                    reference.clone(),
                    subject.clone(),
                    120,
                    150,
                ),
                dure_app::PullRequestEventV1::observed(
                    dure_app::PullRequestEventKindV1::Merged,
                    reference,
                    subject,
                    200,
                    250,
                ),
            ])
            .await
            .unwrap();

        let listed = list(
            &store,
            &Default::default(),
            false,
            AgentSpawnListBody {
                schema_version: 1,
                after: None,
                selector: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(
            listed["runs"][0]["pullRequests"],
            serde_json::json!([{
                "number": 12,
                "url": "https://github.com/example/app/pull/12",
                "source": "run",
                "state": "merged",
                "openedAtMs": 100,
                "closedAtMs": 120,
                "reopenedAtMs": 140,
                "mergedAtMs": 200,
                "checks": {"state":"failed", "headCommit":"a".repeat(40), "atMs":160}
            }, {
                "number": 14,
                "source": "run",
                "url": "https://github.com/example/app/pull/14",
                "state": "closed",
                "openedAtMs": 100,
                "closedAtMs": 120
            }])
        );
        // Every repository is observed, so the page carries no notices.
        assert!(listed.get("pullRequestObservation").is_none());
    }

    /// `dure runs list` and `show` read an Agent's given name from its Runs
    /// (#1978); the handle the Run started with stays its `name`.
    #[tokio::test]
    async fn a_listed_run_carries_the_name_somebody_gave_its_agent() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let providers = crate::provider_extension::test_local_agent_provider_registry();
        let receipt = preview(
            &store,
            &providers,
            "dure-local",
            "generation-1",
            project(),
            request("worker"),
            1,
        )
        .await
        .unwrap();
        crate::agent_spawn_records::prepare(
            &store,
            &receipt,
            std::path::Path::new("/workspace/dure"),
            "Dure",
            "/workspace/dure",
            2,
        )
        .await
        .unwrap();
        let listed = async || {
            let body = AgentSpawnListBody {
                schema_version: 1,
                after: None,
                selector: None,
            };
            list(&store, &Default::default(), false, body)
                .await
                .unwrap()["runs"][0]
                .clone()
        };
        assert!(listed().await.get("givenName").is_none());

        let name = dure_app::AgentNameInputV1::new("서버 메시지").unwrap();
        store
            .rename_agent(
                &receipt.plan.agent_id,
                Some(&name),
                dure_app::AgentNamedByV1::Person,
                false,
            )
            .await
            .unwrap();
        let run = listed().await;
        assert_eq!(run["givenName"], "서버 메시지");
        assert_eq!(run["name"], "worker");

        let selected = async |selector: &str| {
            let body = AgentSpawnListBody {
                schema_version: 1,
                after: None,
                selector: Some(selector.into()),
            };
            list(&store, &Default::default(), false, body)
                .await
                .map(|page| page["runs"].as_array().unwrap().len())
        };
        for typed in ["서버 메시지", " 서버  메시지 ", "worker", "Worker"] {
            assert_eq!(selected(typed).await.unwrap(), 1, "{typed:?}");
        }
        assert_eq!(selected("서버").await.unwrap(), 0);
        assert_eq!(selected(receipt.plan.agent_id.as_str()).await.unwrap(), 1);
        for nothing in ["", "  ", "\n"] {
            assert_eq!(
                selected(nothing).await.unwrap_err(),
                "agent_spawn_list_request_invalid"
            );
        }
    }

    /// One Agent's handle that is another's name lists both: which was meant
    /// is for whoever asked to say.
    #[tokio::test]
    async fn a_handle_that_is_another_agents_name_lists_both() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let providers = crate::provider_extension::test_local_agent_provider_registry();
        let mut agents = Vec::new();
        for name in ["fix-login", "fix-login-2"] {
            let mut wanted = request(name);
            wanted.provider_id = ProviderIdV1::new("pi").unwrap();
            wanted.idempotency_key = name.into();
            let receipt = preview(
                &store,
                &providers,
                "dure-local",
                "generation-1",
                project(),
                wanted,
                1,
            )
            .await
            .unwrap();
            crate::agent_spawn_records::prepare(
                &store,
                &receipt,
                std::path::Path::new("/workspace/dure"),
                "Dure",
                "/workspace/dure",
                2,
            )
            .await
            .unwrap();
            agents.push(receipt.plan.agent_id);
        }
        store
            .rename_agent(
                &agents[1],
                Some(&dure_app::AgentNameInputV1::new("fix-login").unwrap()),
                dure_app::AgentNamedByV1::Person,
                false,
            )
            .await
            .unwrap();
        for (selector, count) in [
            ("fix-login", 2),
            ("fix-login-2", 1),
            (agents[0].as_str(), 1),
        ] {
            let body = AgentSpawnListBody {
                schema_version: 1,
                after: None,
                selector: Some(selector.into()),
            };
            let page = list(&store, &Default::default(), false, body)
                .await
                .unwrap();
            assert_eq!(page["runs"].as_array().unwrap().len(), count, "{selector}");
        }
    }

    #[tokio::test]
    async fn parent_link_is_recorded_listed_and_fenced_by_the_idempotency_key() {
        let fixture = ReplayFixture::new().await;
        let parent = AgentSpawnParentV1 {
            session_id: "session-lead".into(),
            workspace_id: "workspace-lead".into(),
        };
        let mut linked = request("pi-child");
        linked.provider_id = ProviderIdV1::new("pi").unwrap();
        linked.parent = Some(parent.clone());
        let receipt = fixture.preview(linked.clone(), 1).await.unwrap();
        assert_eq!(receipt.plan.request.parent, Some(parent.clone()));
        let AgentSpawnLaunchPlanV1::NativeCli { session_id, .. } = &receipt.plan.launch else {
            panic!("expected a native test launch");
        };

        let listed = fixture.list(None).await;
        assert_eq!(
            listed["runs"][0]["parent"],
            serde_json::json!({ "sessionId": "session-lead", "workspaceId": "workspace-lead" })
        );
        assert_eq!(
            listed["runs"][0]["sessionId"],
            serde_json::json!(session_id)
        );

        let mut unlinked = linked.clone();
        unlinked.parent = None;
        let mut relinked = linked.clone();
        relinked.parent = Some(AgentSpawnParentV1 {
            session_id: "session-other".into(),
            ..parent
        });
        for divergent in [unlinked, relinked] {
            assert_eq!(
                fixture.preview(divergent, 2).await.unwrap_err(),
                "agent_spawn_idempotency_conflict"
            );
        }
        let replay = fixture.preview(linked, 3).await.unwrap();
        assert_eq!(replay, receipt);
    }

    #[tokio::test]
    async fn parent_agent_is_recorded_listed_and_fenced_by_the_idempotency_key() {
        let fixture = ReplayFixture::new().await;
        let parent_agent = AgentSpawnParentAgentV1 {
            agent_id: AgentIdV1::new("agent-coordinator").unwrap(),
        };
        let mut linked = request("pi-child");
        linked.provider_id = ProviderIdV1::new("pi").unwrap();
        linked.parent_agent = Some(parent_agent.clone());
        let receipt = fixture.preview(linked.clone(), 1).await.unwrap();
        assert_eq!(receipt.plan.request.parent_agent, Some(parent_agent));
        assert_eq!(receipt.plan.request.parent, None);

        let listed = fixture.list(None).await;
        assert_eq!(
            listed["runs"][0]["parentAgent"],
            serde_json::json!({ "agentId": "agent-coordinator" })
        );
        assert!(listed["runs"][0].get("parent").is_none());

        let mut unlinked = linked.clone();
        unlinked.parent_agent = None;
        let mut relinked = linked.clone();
        relinked.parent_agent = Some(AgentSpawnParentAgentV1 {
            agent_id: AgentIdV1::new("agent-other").unwrap(),
        });
        for divergent in [unlinked, relinked] {
            assert_eq!(
                fixture.preview(divergent, 2).await.unwrap_err(),
                "agent_spawn_idempotency_conflict"
            );
        }
        let replay = fixture.preview(linked, 3).await.unwrap();
        assert_eq!(replay, receipt);
    }

    #[tokio::test]
    async fn send_delivery_is_recorded_listed_and_fenced_by_the_idempotency_key() {
        let fixture = ReplayFixture::new().await;
        let mut inbox = request("codex-inbox");
        inbox.interaction_preference = Some(AgentSpawnInteractionPreferenceV1::NativeCli);
        inbox.send_delivery = Some(AgentSpawnSendDeliveryV1::Inbox);
        let receipt = fixture.preview(inbox.clone(), 1).await.unwrap();
        assert_eq!(
            receipt.plan.request.send_delivery,
            Some(AgentSpawnSendDeliveryV1::Inbox)
        );

        let listed = fixture
            .list(Some(receipt.plan.agent_id.as_str().into()))
            .await;
        assert_eq!(
            listed["runs"][0]["sendDelivery"],
            serde_json::json!("inbox")
        );
        assert!(
            crate::control_plane_build_identity::capabilities()
                .iter()
                .any(|capability| capability == "agent_spawn.send_delivery.v1")
        );

        // Whoever starts the Run chooses once: the same key without it is a
        // different Run, so a retry can't drop the choice.
        let mut terminal = inbox.clone();
        terminal.send_delivery = None;
        assert_eq!(
            fixture.preview(terminal, 2).await.unwrap_err(),
            "agent_spawn_idempotency_conflict"
        );

        // An inbox needs a terminal Session, which only native_cli plans.
        let mut unpinned = request("codex-unpinned");
        unpinned.idempotency_key = "spawn-request-unpinned".into();
        unpinned.send_delivery = Some(AgentSpawnSendDeliveryV1::Inbox);
        assert_eq!(
            fixture.preview(unpinned, 3).await.unwrap_err(),
            "agent_spawn_plan_invalid"
        );
    }

    #[tokio::test]
    async fn agent_name_supplied_is_recorded_listed_and_fenced_by_the_idempotency_key() {
        let fixture = ReplayFixture::new().await;

        let mut named = request("lead-auth");
        named.idempotency_key = "lead-auth-request".into();
        named.agent_name_supplied = true;
        let receipt = fixture.preview(named.clone(), 1).await.unwrap();
        assert!(receipt.plan.request.agent_name_supplied);
        assert_eq!(
            fixture
                .list(Some(receipt.plan.agent_id.as_str().into()))
                .await["runs"][0]["agentNameSupplied"],
            serde_json::json!(true)
        );
        assert!(
            crate::control_plane_build_identity::capabilities()
                .iter()
                .any(|capability| capability == "agent_spawn.agent_name_supplied.v1")
        );

        // A retry that doesn't record it, as an older CLI's, replays the
        // recorded plan, so the fact stays.
        let mut unrecorded = named;
        unrecorded.agent_name_supplied = false;
        assert_eq!(fixture.preview(unrecorded, 2).await.unwrap(), receipt);

        // A Run without the fact, as every Run started before it: a name
        // Dure made up ends in its key's digest, and the app's Add Agent names
        // its Runs itself. Any other name was given, whatever the key.
        let scheduled = agent_name::made_up_agent_name("scheduled", "schedule-run-0123");
        for (sequence, (key, name, supplied)) in [
            ("run-0a1b2c3d4e5f", "lead-billing", true),
            ("lead-search-request-1", "lead-search", true),
            ("run-9f8e7d6c5b4a", "codex-af9cec785adf", false),
            ("schedule-run-0123", scheduled.as_str(), false),
            ("add-agent:action-1", "research", false),
        ]
        .into_iter()
        .enumerate()
        {
            let mut older = request(name);
            older.idempotency_key = key.into();
            let older = fixture.preview(older, 3 + sequence as i64).await.unwrap();
            assert_eq!(
                fixture
                    .list(Some(older.plan.agent_id.as_str().into()))
                    .await["runs"][0]["agentNameSupplied"],
                serde_json::json!(supplied),
                "{name} under {key}"
            );
        }
    }

    #[tokio::test]
    async fn a_plan_recorded_before_the_name_fact_replays_for_a_retry_that_records_it() {
        let fixture = ReplayFixture::new().await;

        // A named Run planned before this build, retried with the same
        // --name, and an older `dure runs resume` whose Apply line passes its
        // made-up name on as --name.
        let resume_key = "resume-0a1b2c3d4e5f";
        for (sequence, (key, name)) in [
            ("lead-auth-request", "lead-auth".to_owned()),
            (
                resume_key,
                agent_name::made_up_agent_name("codex-resume", resume_key),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let sequence = 1 + 2 * sequence as i64;
            let mut legacy = request(&name);
            legacy.idempotency_key = key.into();
            let receipt = fixture.preview(legacy.clone(), sequence).await.unwrap();
            assert!(!receipt.plan.request.agent_name_supplied);
            let mut retry = legacy;
            retry.agent_name_supplied = true;
            assert_eq!(
                fixture.preview(retry, sequence + 1).await.unwrap(),
                receipt,
                "{name}"
            );
        }

        // A plan that records the fact still refuses a retry whose made-up
        // name shows it wasn't given.
        let key = "run-0a1b2c3d4e5f";
        let mut recorded = request(&agent_name::made_up_agent_name("codex", key));
        recorded.idempotency_key = key.into();
        recorded.agent_name_supplied = true;
        fixture.preview(recorded.clone(), 5).await.unwrap();
        recorded.agent_name_supplied = false;
        assert_eq!(
            fixture.preview(recorded, 6).await.unwrap_err(),
            "agent_spawn_idempotency_conflict"
        );
    }

    #[tokio::test]
    async fn launch_selection_divergence_is_an_idempotency_conflict() {
        let fixture = ReplayFixture::new().await;
        let mut selected = request("codex-1");
        selected.model = Some(AgentSpawnModelSelectionV1::parse("opus").unwrap());
        let first = fixture.preview(selected.clone(), 1).await.unwrap();
        assert_eq!(first.plan.request.model, selected.model);

        let mut other = request("codex-1");
        other.model = Some(AgentSpawnModelSelectionV1::parse("sonnet").unwrap());
        let mut other_effort = selected.clone();
        other_effort.effort = Some(AgentSpawnEffortSelectionV1::parse("xhigh").unwrap());
        for divergent in [request("codex-1"), other, other_effort] {
            assert_eq!(
                fixture.preview(divergent, 2).await.unwrap_err(),
                "agent_spawn_idempotency_conflict"
            );
        }

        let replay = fixture.preview(selected, 3).await.unwrap();
        assert_eq!(replay, first);
    }

    #[tokio::test]
    async fn a_permission_restart_checks_only_the_providers_covered_by_the_capability() {
        use serde_json::json;
        let query = |id| json!({ "schemaVersion": 1, "providerId": id });
        assert_eq!(
            command_approval(&query("cline")).await.unwrap(),
            json!({ "schemaVersion": 1, "available": true })
        );
        assert!(command_approval(&query("goose")).await.is_err());
        let provider = ProviderIdV1::new("oh-my-pi").unwrap();
        assert_eq!(
            command_approval(&query("oh-my-pi")).await.unwrap()["available"],
            json!(crate::provider_executable::terminal_approval_available(&provider).await)
        );
    }

    #[tokio::test]
    async fn only_an_explicit_approval_choice_requires_a_verified_installation() {
        let fixture = ReplayFixture::new().await;
        let mut intent = request("unchecked");
        intent.provider_id = ProviderIdV1::new("oh-my-pi").unwrap();
        fixture.preview(intent.clone(), 2).await.unwrap();
        intent.permission_override = Some(ProviderLaunchPermissionOverrideV1::RequireApprovals);
        intent.idempotency_key = "requires-proof".into();
        let installation =
            crate::provider_executable::terminal_approval_available(&intent.provider_id).await;
        let result = fixture.preview(intent, 3).await;
        match installation {
            Some(true) => assert!(result.is_ok()),
            Some(false) => assert_eq!(
                provider_preflight_reason(&result.unwrap_err()),
                Some("approval_switch_unavailable")
            ),
            None => assert_eq!(
                provider_preflight_reason(&result.unwrap_err()),
                Some("approval_check_failed")
            ),
        }
    }

    #[tokio::test]
    async fn unsupported_saved_bypass_uses_provider_rules_but_an_explicit_bypass_fails() {
        let fixture = ReplayFixture::new().await;
        let mut intent = request("droid-default");
        intent.provider_id = ProviderIdV1::new("droid").unwrap();
        fixture
            .store
            .put_provider_launch_defaults(
                &ProviderLaunchDefaultsPutRequestV1 {
                    schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1,
                    idempotency_key: "old-default".into(),
                    expected_revision: 0,
                    defaults: BTreeMap::from([(
                        intent.provider_id.clone(),
                        ProviderLaunchDefaultV1::new(
                            ProviderLaunchPermissionModeV1::BypassApprovals,
                        ),
                    )]),
                },
                1,
            )
            .await
            .unwrap();
        let receipt = fixture.preview(intent.clone(), 2).await.unwrap();
        assert_eq!(
            receipt.plan.request.permission_mode,
            ProviderPermissionModeV1::Default
        );
        assert_eq!(fixture.preview(intent.clone(), 3).await.unwrap(), receipt);
        intent.permission_override = Some(ProviderLaunchPermissionOverrideV1::BypassApprovals);
        intent.idempotency_key = "explicit-bypass".into();
        assert!(
            fixture
                .preview(intent, 4)
                .await
                .unwrap_err()
                .ends_with("permission_mode_unsupported")
        );
    }

    #[tokio::test]
    async fn inherited_bypass_uses_existing_actual_argv_mapping_for_both_providers() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let providers = crate::provider_extension::test_local_agent_provider_registry();
        store
            .put_provider_launch_defaults(
                &ProviderLaunchDefaultsPutRequestV1 {
                    schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1,
                    idempotency_key: "both-provider-defaults".into(),
                    expected_revision: 0,
                    defaults: BTreeMap::from_iter(["codex", "claude"].map(|provider| {
                        (
                            ProviderIdV1::new(provider).unwrap(),
                            ProviderLaunchDefaultV1::new(
                                ProviderLaunchPermissionModeV1::BypassApprovals,
                            ),
                        )
                    })),
                },
                1,
            )
            .await
            .unwrap();

        for (provider, arguments) in [
            (
                "codex",
                crate::provider_extension::test_codex_provider_arguments(
                    ProviderPermissionModeV1::SkipPermissions,
                ),
            ),
            (
                "claude",
                vec![
                    "--settings".into(),
                    "/fixture/managed-claude-settings.json".into(),
                    "--dangerously-skip-permissions".into(),
                ],
            ),
        ] {
            let mut intent = request(&format!("{provider}-inherit"));
            intent.idempotency_key = format!("spawn-{provider}-inherit");
            intent.provider_id = ProviderIdV1::new(provider).unwrap();
            let receipt = preview(
                &store,
                &providers,
                "dure-local",
                "generation-1",
                project(),
                intent,
                2,
            )
            .await
            .unwrap();
            assert_eq!(
                receipt.plan.request.permission_mode,
                AgentSpawnPermissionModeV1::SkipPermissions
            );
            assert_eq!(
                providers
                    .launch_plan(
                        &receipt.plan.request.provider_id,
                        &receipt.plan.request.permission_mode,
                        receipt.plan.request.model.as_ref(),
                        receipt.plan.request.effort.as_ref(),
                        None,
                    )
                    .unwrap()
                    .unwrap()
                    .arguments,
                arguments
            );
        }
    }

    #[tokio::test]
    async fn unavailable_provider_returns_typed_failure_without_a_plan() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let providers = crate::provider_extension::test_local_agent_provider_registry();
        let mut intent = request("unknown-inherit");
        intent.idempotency_key = "spawn-unknown-inherit".into();
        intent.provider_id = ProviderIdV1::new("unknown").unwrap();

        assert_eq!(
            preview(
                &store,
                &providers,
                "dure-local",
                "generation-1",
                project(),
                intent,
                1,
            )
            .await
            .unwrap_err(),
            "agent_spawn_provider_unavailable"
        );
        assert!(
            store
                .agent_spawn_receipt_by_idempotency_key("spawn-unknown-inherit")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn service_resolved_base_replays_the_persisted_base_only_for_the_same_branch() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let providers = crate::provider_extension::test_local_agent_provider_registry();
        let first = preview_with_service_resolved_base(
            &store,
            &providers,
            "dure-local",
            "generation-1",
            project(),
            dedicated_request(&"a".repeat(40), "agent/codex-1"),
            1,
        )
        .await
        .unwrap();

        let replay = preview_with_service_resolved_base(
            &store,
            &providers,
            "dure-local",
            "generation-1",
            project(),
            dedicated_request(&"b".repeat(40), "agent/codex-1"),
            2,
        )
        .await
        .unwrap();
        assert_eq!(replay, first);

        assert_eq!(
            preview(
                &store,
                &providers,
                "dure-local",
                "generation-1",
                project(),
                dedicated_request(&"b".repeat(40), "agent/codex-1"),
                3,
            )
            .await
            .unwrap_err(),
            "agent_spawn_idempotency_conflict"
        );
        assert_eq!(
            preview_with_service_resolved_base(
                &store,
                &providers,
                "dure-local",
                "generation-1",
                project(),
                dedicated_request(&"b".repeat(40), "agent/other"),
                4,
            )
            .await
            .unwrap_err(),
            "agent_spawn_idempotency_conflict"
        );
    }
}
