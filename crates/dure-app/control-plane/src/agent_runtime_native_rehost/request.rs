use super::*;
use crate::agent_runtime_session_lookup::session_owners;

/// Both client forms converge on the same native proof and binding transaction.
#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum RequestV1 {
    Explicit(Box<AgentRuntimeNativeRehostBodyV1>),
    CompletedOperation(CompletedOperationV1),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CompletedOperationV1 {
    schema_version: u16,
    agent_id: AgentIdV1,
    operation_id: OperationIdV1,
    source_session_id: String,
    source_workspace_id: String,
}

/// Publishes a completed managed rehost to `agent_id`, as `dure hmux rehost
/// publish` asks: the stranded-rehost sweep does it for one it finished.
pub(crate) async fn publish_completed(
    state: &ServiceState,
    agent_id: AgentIdV1,
    operation_id: OperationIdV1,
    source_session_id: String,
    source_workspace_id: String,
) -> Result<
    crate::agent_runtime_transition_apply::AgentRuntimeTransitionApplyReceiptV1,
    BackendDispatchError,
> {
    let request = CompletedOperationV1 {
        schema_version: AGENT_RUNTIME_NATIVE_REHOST_SCHEMA_VERSION_V1,
        agent_id,
        operation_id,
        source_session_id,
        source_workspace_id,
    };
    apply(state, RequestV1::CompletedOperation(request)).await
}

pub(crate) async fn apply(
    state: &ServiceState,
    request: RequestV1,
) -> Result<
    crate::agent_runtime_transition_apply::AgentRuntimeTransitionApplyReceiptV1,
    BackendDispatchError,
> {
    let request = match request {
        RequestV1::Explicit(body) => return super::apply(state, *body).await,
        RequestV1::CompletedOperation(request) => request,
    };
    if request.schema_version != AGENT_RUNTIME_NATIVE_REHOST_SCHEMA_VERSION_V1 {
        return Err(conflict());
    }
    let _agent_guard = state.agent_operations.acquire(&request.agent_id).await;
    let receipt = read_receipt(
        state.hmux_identity.discovery_root.clone(),
        request.operation_id.as_str().into(),
        request.source_session_id,
        request.source_workspace_id,
    )
    .await?;
    let resolution = ManagedRehostResolution::from_receipts(
        receipt.operation_id(),
        receipt.source_stop_receipt(),
        receipt.replacement_receipt(),
    )
    .map_err(|_| conflict())?;
    let provider_id =
        ProviderIdV1::new(receipt.replacement_receipt().provider_id()).map_err(|_| conflict())?;
    let source = source_projection::read(state, &request.agent_id, &provider_id).await?;
    if source
        .repair_record
        .as_ref()
        .is_some_and(|transition| transition.replacement_authority.is_some())
    {
        // Receipt publication does not authorize stopping another repair target.
        return Err(BackendDispatchError::terminal(
            "agent_runtime_native_rehost_explicit_recovery_required",
        ));
    }
    let target_credential =
        credential_from_launch(state, &provider_id, receipt.launch_reference()).await?;
    super::apply_locked(
        state,
        AgentRuntimeNativeRehostBodyV1 {
            schema_version: request.schema_version,
            agent_id: request.agent_id,
            operation_id: request.operation_id,
            provider_id,
            target_credential,
            source: resolution.source_generation().clone(),
            target: resolution.current_generation().clone(),
        },
        source,
    )
    .await
}

async fn credential_from_launch(
    state: &ServiceState,
    provider_id: &ProviderIdV1,
    launch_reference: Option<&str>,
) -> Result<AgentRuntimeNativeRehostCredentialV1, BackendDispatchError> {
    Ok(match launch_reference {
        None => AgentRuntimeNativeRehostCredentialV1::ProviderDefault,
        Some(reference) => {
            let credential = state
                .credential_profiles
                .registered_launch_reference(provider_id, reference)
                .await
                .map_err(credential_error)?;
            AgentRuntimeNativeRehostCredentialV1::CredentialReference {
                reference_id: credential.profile().reference_id.clone(),
            }
        }
    })
}

/// Publishes the current Hmux successor of the session the Agent's binding
/// names, as the observation of a retired source does, for a supervisor that
/// found the Agent bound to the source of a completed rehost (#2958). False
/// when the binding names another session by now, or Hmux resolves no
/// successor of it.
pub(crate) async fn publish_successor_of(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    provider_id: &ProviderIdV1,
    source_session_id: &str,
    source_workspace_id: &str,
) -> Result<bool, BackendDispatchError> {
    let _agent_guard = state.agent_operations.acquire(agent_id).await;
    let source = source_projection::read(state, agent_id, provider_id).await?;
    if source.authority.binding.session_id != source_session_id
        || source.authority.runtime_workspace_id != source_workspace_id
    {
        return Ok(false);
    }
    publish_swept_successor_locked(state, &source.selection, &source.authority).await
}

/// The caller holds the Agent operation lock and has observed a retired or
/// unavailable Stable native source, or a RepairRequired/Admitted transition
/// whose native source was replaced in Hmux. Publication consumes completed
/// receipts (`managed_rehost_exact_fence_v1` and `managed_replace_current_v1`);
/// it must never execute a native operation or retire another repair target.
///
/// The session it publishes is told nothing here: the change that asks for
/// this goes on with that session, and must not find it busy with a notice
/// of Dure's own. Where the change then leaves that session as it is, a
/// restored one stays untold of what it may have missed (#3988).
pub(crate) async fn publish_completed_successor_locked(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<bool, BackendDispatchError> {
    Ok(completed_successor_locked(state, selection, authority)
        .await?
        .is_some())
}

/// [`publish_completed_successor_locked`] for a sweep, which has no change
/// of its own to make to the session it publishes: one that brought back a
/// conversation whose session before had ended is told what it may have
/// missed (#2954).
pub(crate) async fn publish_swept_successor_locked(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<bool, BackendDispatchError> {
    let Some(published) = completed_successor_locked(state, selection, authority).await? else {
        return Ok(false);
    };
    if let Some(restored) = published.restored {
        restored.tell(state).await;
    }
    Ok(true)
}

/// The successor a publication made the Agent's session: a restored one
/// when the conversation's session before had ended.
struct PublishedSuccessor {
    restored: Option<RestoredSession>,
}

/// Publishes the completed successor of the Agent's source, when Hmux
/// resolves one.
async fn completed_successor_locked(
    state: &ServiceState,
    selection: &AgentRuntimeSelectionV1,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<Option<PublishedSuccessor>, BackendDispatchError> {
    let source =
        source_projection::read(state, &selection.agent_id, &selection.provider_id).await?;
    if source.selection != *selection || source.authority != *authority || source.source_stopped {
        return Err(conflict());
    }
    ensure_no_other_target(&source)?;
    let Some(resolution) = resolve_successor(state, authority).await? else {
        return Ok(None);
    };
    publish_successor(state, source, resolution).await.map(Some)
}

/// The Agent's native source as it is recorded now, for a caller that holds
/// the Agent's operation lock.
pub(crate) async fn native_source(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    provider_id: &ProviderIdV1,
) -> Result<source_projection::NativeSourceProjection, BackendDispatchError> {
    source_projection::read(state, agent_id, provider_id).await
}

/// Publishes the successor that is seen running, for a stop that is about to
/// end it, and names its session and workspace when it can't. Unlike
/// [`publish_completed_successor_locked`] it also takes a source that was
/// stopped before, since the Agent does not stay started. One another Agent
/// holds is that Agent's. The caller holds the Agent operation lock.
pub(crate) async fn publish_running_successor_locked(
    state: &ServiceState,
    source: source_projection::NativeSourceProjection,
) -> Result<(), (String, String)> {
    let Ok(Some(resolution)) = resolve_successor(state, &source.authority).await else {
        return Ok(());
    };
    let current = resolution.current_generation();
    let session_id = current.session_id().to_string();
    let workspace_id = current.workspace_id().to_string();
    let seen = inspect_generation(state, current).await;
    if !seen.is_ok_and(|seen| !seen.is_exited_exact()) {
        return Ok(());
    }
    let holders = session_owners(state, &session_id, Some(&workspace_id), 2).await;
    if holders.is_some_and(|holders| {
        holders
            .iter()
            .any(|holder| holder.binding.agent_id != source.selection.agent_id)
    }) {
        return Ok(());
    }
    // The stop that asked for this ends the session: it is told nothing.
    let published = match ensure_no_other_target(&source) {
        Ok(()) => publish_successor(state, source, resolution).await.map(drop),
        Err(error) => Err(error),
    };
    published.map_err(|_| (session_id, workspace_id))
}

/// Publication takes a source with a repair only while nothing else was
/// started for it.
fn ensure_no_other_target(
    source: &source_projection::NativeSourceProjection,
) -> Result<(), BackendDispatchError> {
    use dure_app::AgentRuntimeTransitionStateV1;

    if source.repair_record.as_ref().is_some_and(|transition| {
        transition.replacement_authority.is_some()
            || !(transition.state == AgentRuntimeTransitionStateV1::RepairRequired
                || (transition.state == AgentRuntimeTransitionStateV1::Admitted
                    && transition.deferred_target.is_none()))
    }) {
        return Err(conflict());
    }
    Ok(())
}

pub(super) async fn resolve_successor(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<Option<Box<ManagedRehostResolution>>, BackendDispatchError> {
    use hmux_client::recovery_journal::{
        ManagedRehostResolutionLookup, resolve_managed_rehost_current,
    };

    let root = state.hmux_identity.discovery_root.clone();
    let workspace = authority.runtime_workspace_id.clone();
    let session = authority.binding.session_id.clone();
    let lookup = tokio::task::spawn_blocking(move || {
        resolve_managed_rehost_current(&root, &workspace, &session)
    })
    .await
    .map_err(|error| Stage::LineageResolution.unavailable(error.to_string()))?
    .map_err(|error| Stage::LineageResolution.unavailable(error))?;
    match lookup {
        ManagedRehostResolutionLookup::NotFound => Ok(None),
        ManagedRehostResolutionLookup::RetryRequired { .. } => {
            // A pending operation that no client finishes stays pending until
            // the hub resumes or expires it; a stuck observation is the kick.
            state.managed_rehost_recovery_wake.notify_one();
            Err(Stage::LineageResolution.unavailable("hmux_managed_rehost_retry_required"))
        }
        ManagedRehostResolutionLookup::Resolved(resolution) => Ok(Some(resolution)),
    }
}

/// Whether Hmux put another session in the place of the recorded one, which
/// [`publish_completed_successor_locked`] would make the Agent's.
pub(crate) async fn has_successor(
    state: &ServiceState,
    authority: &AgentCheckpointBindingAuthorityV1,
) -> Result<bool, BackendDispatchError> {
    let resolution = resolve_successor(state, authority).await?;
    Ok(resolution.is_some_and(|resolution| {
        !generation_matches_authority(resolution.current_generation(), authority)
    }))
}

/// Publishes `resolution`'s current session as the Agent's.
async fn publish_successor(
    state: &ServiceState,
    source: source_projection::NativeSourceProjection,
    resolution: Box<ManagedRehostResolution>,
) -> Result<PublishedSuccessor, BackendDispatchError> {
    let selection = source.selection.clone();
    let authority = &source.authority;
    if !generation_matches_authority(resolution.source_generation(), authority)
        || resolution.provider_id() != selection.provider_id.as_str()
    {
        return Err(conflict());
    }
    let verified = verify_resolved_hmux(state, &resolution).await?;
    let target_credential = match verified.receipt.provider_state_environment() {
        Some(observed_environment) => {
            let profile = state
                .credential_profiles
                .resolve_observed_native_environment(
                    &selection.provider_id,
                    observed_environment,
                    verified.receipt.launch_reference(),
                    verified.target_created_unix_ms,
                )
                .await
                .map_err(credential_error)?;
            match profile {
                AgentExecutionProfileV1::ProviderDefault => {
                    AgentRuntimeNativeRehostCredentialV1::ProviderDefault
                }
                AgentExecutionProfileV1::CredentialReference { reference_id, .. } => {
                    AgentRuntimeNativeRehostCredentialV1::CredentialReference { reference_id }
                }
            }
        }
        None => {
            credential_from_launch(
                state,
                &selection.provider_id,
                verified.receipt.launch_reference(),
            )
            .await?
        }
    };
    if !state.is_mutation_authority() {
        return Err("runtime_idle_authority_unavailable".into());
    }
    publish_verified_locked(
        state,
        AgentRuntimeNativeRehostBodyV1 {
            schema_version: AGENT_RUNTIME_NATIVE_REHOST_SCHEMA_VERSION_V1,
            agent_id: selection.agent_id.clone(),
            operation_id: OperationIdV1::new(verified.receipt.operation_id())
                .map_err(|_| conflict())?,
            provider_id: selection.provider_id.clone(),
            target_credential,
            source: resolution.source_generation().clone(),
            target: resolution.current_generation().clone(),
        },
        source,
        verified,
    )
    .await
    .map(|(_, restored)| PublishedSuccessor { restored })
}
