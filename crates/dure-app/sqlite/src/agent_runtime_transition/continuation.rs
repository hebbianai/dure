//! A successful resume in another Agent ends a pending Chat wake on the
//! exact conversation. A fork, a preview and a refused launch leave it alone.
use super::*;
use dure_app::{
    AgentRuntimeCloseAdvanceRequestV1, AgentRuntimeCloseAdvanceV1, AgentRuntimeCloseIntentV1,
    AgentRuntimeCloseStoppedTransitionV1, AgentRuntimeReplacementAuthorityUpdateV1,
    AgentRuntimeTargetFailureKindV1, AgentRuntimeTargetFailureV1, AgentSpawnJournalReceiptV1,
    AgentSpawnPlanV1, advance_agent_runtime_close_v1,
};
use sha2::{Digest, Sha256};

impl SqliteDomainStore {
    /// Take the same operation locks as wake and recovery before the launch.
    /// Include sleeping Chats as a wake can race this lookup.
    pub async fn chats_on_resume(
        &self,
        plan: &AgentSpawnPlanV1,
    ) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        if plan.request.provider_conversation_ref.as_option().is_none() {
            return Ok(Vec::new());
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_resume_chats", error))?;
        chats(&mut connection, plan).await
    }
}

async fn chats(
    connection: &mut SqliteConnection,
    plan: &AgentSpawnPlanV1,
) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
    let Some(conversation) = plan.request.provider_conversation_ref.as_option() else {
        return Ok(Vec::new());
    };
    sqlx::query_scalar::<_, String>(
        "SELECT agent_id FROM agent_interaction_sessions
         WHERE provider_conversation_ref = ?1 AND provider_id = ?2 AND agent_id != ?3",
    )
    .bind(conversation)
    .bind(plan.request.provider_id.as_str())
    .bind(plan.agent_id.as_str())
    .fetch_all(connection)
    .await
    .map_err(|error| map_sqlx("read_resume_chats", error))?
    .into_iter()
    .map(|id| {
        AgentIdV1::new(id).map_err(|error| crate::error::corrupt_identifier("resume agent", error))
    })
    .collect()
}

/// Called once, in the transaction committing the new terminal launch.
/// Replaying the event or rebuilding its receipt must never end a later wake.
pub(crate) async fn continued_on(
    connection: &mut SqliteConnection,
    receipt: &AgentSpawnJournalReceiptV1,
) -> Result<(), DomainStoreErrorV1> {
    for agent in chats(connection, &receipt.plan).await? {
        let Some(step) = active_transition_on(connection, &agent).await? else {
            continue;
        };
        if step.state != AgentRuntimeTransitionStateV1::SourceStopped
            || !matches!(
                step.deferred_target,
                Some(AgentRuntimeDeferredTargetV1::Requested { .. })
            )
            || step.intent.target_interaction_profile
                != AgentInteractionProfileV1::StructuredProtocol
            || step.intent.target_provider_id() != &receipt.plan.request.provider_id
            || step.intent.provider_conversation_ref
                != receipt.plan.request.provider_conversation_ref
            || effective_close_for_agent_on(connection, &agent)
                .await?
                .is_some()
        {
            continue;
        }
        let at = receipt.updated_at_ms.max(step.updated_at_ms);
        // A requested target that cannot start keeps the reason in its
        // journal. Its close and supersession publish together, so nothing
        // can offer a repair or restart the now abandoned wake.
        let parked = advance_on(
            connection,
            &AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: step.schema_version,
                operation_id: step.intent.operation_id.clone(),
                expected_journal_revision: step.journal_revision,
                advanced_at_ms: at,
                advance: AgentRuntimeTransitionAdvanceV1::RepairRequired {
                    failure: AgentRuntimeTargetFailureV1::new(
                        AgentRuntimeTargetFailureKindV1::LaunchFailed,
                        "conversation_continued",
                    )?,
                    replacement_authority:
                        AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
                    replacement_workspace: None,
                },
            },
        )
        .await?;
        let key = format!(
            "continued-{:x}",
            Sha256::digest(step.intent.operation_id.as_str())
        );
        let close = crate::agent_runtime_close::admit_on(
            connection,
            &AgentRuntimeCloseIntentV1 {
                schema_version: dure_app::AGENT_RUNTIME_CLOSE_SCHEMA_VERSION_V1,
                operation_id: OperationIdV1::new(&key)
                    .map_err(|error| crate::error::corrupt_identifier("resume close", error))?,
                idempotency_key: key,
                source: step.intent.source,
                source_authority: step.intent.source_authority,
                stopped_transition: Some(AgentRuntimeCloseStoppedTransitionV1 {
                    operation_id: step.intent.operation_id,
                    journal_revision: parked.journal_revision,
                }),
                requested_at_ms: at,
            },
            None,
        )
        .await?;
        let stopped = advance_agent_runtime_close_v1(
            &close,
            &AgentRuntimeCloseAdvanceRequestV1 {
                schema_version: close.schema_version,
                operation_id: close.intent.operation_id.clone(),
                expected_journal_revision: close.journal_revision,
                advance: AgentRuntimeCloseAdvanceV1::Stopped,
                advanced_at_ms: at,
            },
        )?;
        crate::agent_runtime_close::update(connection, &close, &stopped, None).await?;
        let mut retired = parked.clone();
        retired.state = AgentRuntimeTransitionStateV1::Superseded;
        retired.superseded_by_operation_id = Some(receipt.operation_id.clone());
        retired.journal_revision += 1;
        retired.validate()?;
        update_transition(connection, &parked, &retired).await?;
    }
    Ok(())
}
