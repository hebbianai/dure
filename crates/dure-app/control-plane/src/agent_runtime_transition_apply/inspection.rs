use super::*;

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingNativeRehostV1 {
    pub(crate) operation_id: String,
    pub(crate) state: &'static str,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum AgentRuntimeInspectObservationV1 {
    Unmanaged {
        schema_version: u16,
        agent_id: AgentIdV1,
    },
    Closed {
        schema_version: u16,
        agent_id: AgentIdV1,
        operation_id: OperationIdV1,
        stage: dure_app::AgentRuntimeCloseStateV1,
        source: AgentRuntimeSourceSnapshotV1,
        /// Whether an explicit successor may restart this source in place.
        closed_by: dure_app::AgentRuntimeCloseOwnerV1,
        /// The conversation the stopped source retained, if it started one.
        #[serde(skip_serializing_if = "Option::is_none")]
        provider_conversation_ref: Option<String>,
    },
    Transitioning {
        schema_version: u16,
        agent_id: AgentIdV1,
        operation_id: OperationIdV1,
        stage: AgentRuntimeTransitionStateV1,
        journal_revision: i64,
        target_interaction_profile: AgentInteractionProfileV1,
        target_execution_profile: AgentExecutionProfileV1,
        #[serde(skip_serializing_if = "Option::is_none")]
        target_failure: Option<AgentRuntimeTargetFailureV1>,
        #[serde(skip_serializing_if = "Option::is_none")]
        deferred_target: Option<dure_app::AgentRuntimeDeferredTargetV1>,
    },
    Stable {
        schema_version: u16,
        receipt: Box<AgentRuntimeTransitionApplyReceiptV1>,
        /// Present when Hmux's journal holds an unfinished managed rehost for
        /// this native source (#349).
        #[serde(skip_serializing_if = "Option::is_none")]
        pending_native_rehost: Option<PendingNativeRehostV1>,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(crate) enum AgentRuntimeProjectionInspectObservationV1 {
    Unmanaged {
        schema_version: u16,
        agent_id: AgentIdV1,
    },
    Closed {
        schema_version: u16,
        agent_id: AgentIdV1,
        projection_context:
            Box<crate::agent_runtime_projection_context::AgentRuntimeProjectionContextV1>,
        operation_id: OperationIdV1,
        stage: dure_app::AgentRuntimeCloseStateV1,
        source: AgentRuntimeSourceSnapshotV1,
        closed_by: dure_app::AgentRuntimeCloseOwnerV1,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider_conversation_ref: Option<String>,
    },
    Transitioning {
        schema_version: u16,
        agent_id: AgentIdV1,
        projection_context:
            Box<crate::agent_runtime_projection_context::AgentRuntimeProjectionContextV1>,
        operation_id: OperationIdV1,
        stage: AgentRuntimeTransitionStateV1,
        journal_revision: i64,
        target_interaction_profile: AgentInteractionProfileV1,
        target_execution_profile: AgentExecutionProfileV1,
        #[serde(skip_serializing_if = "Option::is_none")]
        target_failure: Option<AgentRuntimeTargetFailureV1>,
        #[serde(skip_serializing_if = "Option::is_none")]
        deferred_target: Option<dure_app::AgentRuntimeDeferredTargetV1>,
    },
    Stable {
        schema_version: u16,
        projection_context:
            Box<crate::agent_runtime_projection_context::AgentRuntimeProjectionContextV1>,
        receipt: Box<AgentRuntimeTransitionApplyReceiptV1>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pending_native_rehost: Option<PendingNativeRehostV1>,
    },
}

/// Checks Hmux's recovery journal for an unfinished managed rehost targeting
/// this native source (#349). Read-only; never mutates or starts a rehost.
pub(crate) async fn pending_native_rehost_for(
    state: &ServiceState,
    authority: &dure_app::AgentCheckpointBindingAuthorityV1,
) -> Option<PendingNativeRehostV1> {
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
    .ok()?
    .ok()?;
    match lookup {
        ManagedRehostResolutionLookup::RetryRequired { operation_id } => {
            Some(PendingNativeRehostV1 {
                operation_id,
                state: "applying",
            })
        }
        ManagedRehostResolutionLookup::NotFound | ManagedRehostResolutionLookup::Resolved(_) => {
            None
        }
    }
}

/// Returns the committed runtime authority without probing or starting either
/// provider surface. Pane routing uses this snapshot to converge local
/// presentation after a response loss or desktop restart.
pub(crate) async fn inspect(
    state: &ServiceState,
    body: AgentRuntimeInspectBodyV1,
) -> Result<AgentRuntimeInspectObservationV1, String> {
    if body.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1 {
        return Err("agent_runtime_inspect_request_invalid".into());
    }
    let _agent_guard = state.agent_operations.acquire(&body.agent_id).await;
    let observed = crate::agent_runtime_projection::read_locked(state, &body.agent_id).await?;
    inspect_observed(state, body.agent_id, observed).await
}

async fn inspect_observed(
    state: &ServiceState,
    agent_id: AgentIdV1,
    observed: crate::agent_runtime_projection::AgentRuntimeObservedV1,
) -> Result<AgentRuntimeInspectObservationV1, String> {
    match observed {
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Unmanaged => {
            Ok(AgentRuntimeInspectObservationV1::Unmanaged {
                schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
                agent_id,
            })
        }
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Closed { close, owner } => {
            Ok(AgentRuntimeInspectObservationV1::Closed {
                schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
                agent_id,
                operation_id: close.intent.operation_id.clone(),
                stage: close.state,
                source: AgentRuntimeSourceSnapshotV1::from(&close.intent.source),
                closed_by: owner,
                provider_conversation_ref: close
                    .intent
                    .source_authority
                    .provider_conversation_ref()
                    .map(str::to_owned),
            })
        }
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Transitioning {
            transition,
            ..
        } => Ok(AgentRuntimeInspectObservationV1::Transitioning {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id,
            operation_id: transition.intent.operation_id,
            stage: transition.state,
            journal_revision: transition.journal_revision,
            target_interaction_profile: transition.intent.target_interaction_profile,
            target_execution_profile: transition.intent.target_execution_profile,
            target_failure: transition.target_failure,
            deferred_target: transition.deferred_target,
        }),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => {
            let pending_native_rehost = match authority.as_ref() {
                AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                    pending_native_rehost_for(state, authority).await
                }
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. } => None,
            };
            Ok(AgentRuntimeInspectObservationV1::Stable {
                schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
                receipt: Box::new(stable_runtime_receipt(state, &selection, &authority).await?),
                pending_native_rehost,
            })
        }
    }
}

pub(crate) async fn inspect_projection(
    state: &ServiceState,
    body: AgentRuntimeInspectBodyV1,
) -> Result<AgentRuntimeProjectionInspectObservationV1, String> {
    if body.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1 {
        return Err("agent_runtime_projection_inspect_request_invalid".into());
    }
    let _agent_guard = state.agent_operations.acquire(&body.agent_id).await;
    let observed = crate::agent_runtime_projection::read_locked(state, &body.agent_id).await?;
    project_inspection(
        state,
        inspect_observed(state, body.agent_id, observed).await?,
    )
    .await
}

/// The projection a change answers with once it ran, from a single read.
pub(super) async fn inspect_projection_locked(
    state: &ServiceState,
    agent_id: AgentIdV1,
) -> Result<AgentRuntimeProjectionInspectObservationV1, String> {
    let observed = crate::agent_runtime_projection::read_locked(state, &agent_id).await?;
    project_inspection(state, inspect_observed(state, agent_id, observed).await?).await
}

async fn project_inspection(
    state: &ServiceState,
    inspection: AgentRuntimeInspectObservationV1,
) -> Result<AgentRuntimeProjectionInspectObservationV1, String> {
    match inspection {
        AgentRuntimeInspectObservationV1::Unmanaged {
            schema_version,
            agent_id,
        } => Ok(AgentRuntimeProjectionInspectObservationV1::Unmanaged {
            schema_version,
            agent_id,
        }),
        AgentRuntimeInspectObservationV1::Closed {
            schema_version,
            agent_id,
            operation_id,
            stage,
            source,
            closed_by,
            provider_conversation_ref,
        } => Ok(AgentRuntimeProjectionInspectObservationV1::Closed {
            schema_version,
            projection_context: Box::new(
                crate::agent_runtime_projection_context::read_agent(state, &agent_id).await?,
            ),
            agent_id,
            operation_id,
            stage,
            source,
            closed_by,
            provider_conversation_ref,
        }),
        AgentRuntimeInspectObservationV1::Transitioning {
            schema_version,
            agent_id,
            operation_id,
            stage,
            journal_revision,
            target_interaction_profile,
            target_execution_profile,
            target_failure,
            deferred_target,
        } => {
            let projection_context = Box::new(
                crate::agent_runtime_projection_context::read_agent(state, &agent_id).await?,
            );
            Ok(AgentRuntimeProjectionInspectObservationV1::Transitioning {
                schema_version,
                agent_id,
                projection_context,
                operation_id,
                stage,
                journal_revision,
                target_interaction_profile,
                target_execution_profile,
                target_failure,
                deferred_target,
            })
        }
        AgentRuntimeInspectObservationV1::Stable {
            schema_version,
            receipt,
            pending_native_rehost,
        } => Ok(AgentRuntimeProjectionInspectObservationV1::Stable {
            schema_version,
            projection_context: Box::new(
                crate::agent_runtime_projection_context::read(
                    state,
                    &receipt.agent_id,
                    &receipt.provider_id,
                )
                .await?,
            ),
            receipt,
            pending_native_rehost,
        }),
    }
}
