use super::*;
use crate::backend_log::event::RequestStep as Step;
use crate::managed_rehost_recovery::{PendingNativeRehost, pending_native_rehost};
use crate::request_execution::during;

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
        #[serde(skip_serializing_if = "Option::is_none")]
        continued_in: Option<crate::host_pass::ConversationAgent>,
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
        #[serde(flatten)]
        holder: Option<held_wake::Holder>,
        /// Since when it rests, for one that hibernated and that nothing has
        /// woken (#3928).
        #[serde(skip_serializing_if = "Option::is_none")]
        resting_since_ms: Option<i64>,
        /// The conversation the transition resumes, if it carries one.
        #[serde(skip_serializing_if = "Option::is_none")]
        provider_conversation_ref: Option<String>,
    },
    Stable {
        schema_version: u16,
        #[serde(skip_serializing_if = "Option::is_none")]
        pending_native_rehost: Option<PendingNativeRehost>,
        receipt: Box<AgentRuntimeTransitionApplyReceiptV1>,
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
        continued_in: Option<crate::host_pass::ConversationAgent>,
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
        #[serde(flatten)]
        holder: Option<held_wake::Holder>,
        /// Since when it rests, for one that hibernated and that nothing has
        /// woken (#3928).
        #[serde(skip_serializing_if = "Option::is_none")]
        resting_since_ms: Option<i64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        provider_conversation_ref: Option<String>,
        /// The change the Agent keeps for its rest, or the one that ended
        /// without applying (#3902). The backend's own change carries it.
        #[serde(skip_serializing_if = "Option::is_none")]
        at_rest: Option<Box<AgentRuntimeAtRestProjectionV1>>,
    },
    Stable {
        schema_version: u16,
        projection_context:
            Box<crate::agent_runtime_projection_context::AgentRuntimeProjectionContextV1>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pending_native_rehost: Option<PendingNativeRehost>,
        receipt: Box<AgentRuntimeTransitionApplyReceiptV1>,
        #[serde(skip_serializing_if = "Option::is_none")]
        superseded_by: Option<crate::host_pass::ConversationAgent>,
        /// The change the Agent keeps for its rest, or the one that ended
        /// without applying (#3902).
        #[serde(skip_serializing_if = "Option::is_none")]
        at_rest: Option<Box<AgentRuntimeAtRestProjectionV1>>,
    },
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
    let _agent_guard = during(
        Step::AgentLock,
        state.agent_operations.acquire(&body.agent_id),
    )
    .await;
    inspect_locked(state, body.agent_id).await
}

async fn inspect_locked(
    state: &ServiceState,
    agent_id: AgentIdV1,
) -> Result<AgentRuntimeInspectObservationV1, String> {
    let observed = during(
        Step::RuntimeSnapshot,
        crate::agent_runtime_projection::read_locked(state, &agent_id),
    )
    .await?;
    let resting_since_ms = observed.resting_since_ms();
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
                continued_in: if owner.admits_successor() {
                    during(Step::Continuation, held_wake::continued_in(state, &close)).await
                } else {
                    None
                },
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
            resting_since_ms,
            holder: during(
                Step::ConversationHolder,
                held_wake::holder(state, &transition),
            )
            .await,
            operation_id: transition.intent.operation_id,
            stage: transition.state,
            journal_revision: transition.journal_revision,
            target_interaction_profile: transition.intent.target_interaction_profile,
            target_execution_profile: transition.intent.target_execution_profile,
            target_failure: transition.target_failure,
            deferred_target: transition.deferred_target,
            provider_conversation_ref: transition
                .intent
                .provider_conversation_ref
                .as_option()
                .map(str::to_owned),
        }),
        crate::agent_runtime_projection::AgentRuntimeObservedV1::Stable {
            selection,
            authority,
        } => Ok(AgentRuntimeInspectObservationV1::Stable {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            pending_native_rehost: match authority.as_ref() {
                dure_app::AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                    during(Step::RehostJournal, pending_native_rehost(state, authority)).await
                }
                dure_app::AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. } => None,
            },
            receipt: Box::new(
                during(
                    Step::RuntimeReceipt,
                    stable_runtime_receipt(state, &selection, &authority),
                )
                .await?,
            ),
        }),
    }
}

pub(crate) async fn inspect_projection(
    state: &ServiceState,
    body: AgentRuntimeInspectBodyV1,
) -> Result<AgentRuntimeProjectionInspectObservationV1, String> {
    if body.schema_version != AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1 {
        return Err("agent_runtime_projection_inspect_request_invalid".into());
    }
    let mut projection = {
        let _agent_guard = during(
            Step::AgentLock,
            state.agent_operations.acquire(&body.agent_id),
        )
        .await;
        inspect_projection_locked(state, body.agent_id).await?
    };
    // Never wait on other Hosts while holding the Agent's operation lock.
    if let AgentRuntimeProjectionInspectObservationV1::Stable {
        receipt,
        pending_native_rehost: None,
        superseded_by,
        ..
    } = &mut projection
        && let AgentRuntimeBindingAuthorityV1::NativeCli { authority } = &receipt.authority
    {
        receipt.resume_from_preference = state
            .resume_choices
            .notice(&receipt.agent_id, &authority.terminal_epoch);
        *superseded_by = during(
            Step::SharedConversation,
            crate::host_pass::superseded(state, &receipt.provider_id, Some(authority)),
        )
        .await
        .remove(receipt.agent_id.as_str());
    }
    Ok(projection)
}

/// The projection a change answers with once it ran, from a single read.
pub(super) async fn inspect_projection_locked(
    state: &ServiceState,
    agent_id: AgentIdV1,
) -> Result<AgentRuntimeProjectionInspectObservationV1, String> {
    let inspection = inspect_locked(state, agent_id).await?;
    during(
        Step::ProjectionContext,
        project_inspection(state, inspection),
    )
    .await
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
            continued_in,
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
            continued_in,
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
            holder,
            resting_since_ms,
            provider_conversation_ref,
        } => {
            let projection_context = Box::new(
                crate::agent_runtime_projection_context::read_agent(state, &agent_id).await?,
            );
            Ok(AgentRuntimeProjectionInspectObservationV1::Transitioning {
                schema_version,
                at_rest: at_rest::projected(state, &agent_id).await?,
                agent_id,
                projection_context,
                operation_id,
                stage,
                journal_revision,
                target_interaction_profile,
                target_execution_profile,
                target_failure,
                deferred_target,
                holder,
                resting_since_ms,
                provider_conversation_ref,
            })
        }
        AgentRuntimeInspectObservationV1::Stable {
            schema_version,
            receipt,
            pending_native_rehost,
        } => Ok(AgentRuntimeProjectionInspectObservationV1::Stable {
            schema_version,
            superseded_by: None,
            pending_native_rehost,
            projection_context: Box::new(
                crate::agent_runtime_projection_context::read(
                    state,
                    &receipt.agent_id,
                    &receipt.provider_id,
                    &receipt.authority,
                )
                .await?,
            ),
            at_rest: at_rest::projected(state, &receipt.agent_id).await?,
            receipt,
        }),
    }
}
