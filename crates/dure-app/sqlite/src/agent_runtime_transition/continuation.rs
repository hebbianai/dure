//! A successful resume in another Agent ends a pending Chat wake on the
//! exact conversation. A fork, a preview and a refused launch leave it alone.
use super::*;
use dure_app::{
    AgentRuntimeCloseAdvanceRequestV1, AgentRuntimeCloseAdvanceV1, AgentRuntimeCloseIntentV1,
    AgentRuntimeCloseStoppedTransitionV1, AgentRuntimeReplacementAuthorityUpdateV1,
    AgentRuntimeTargetFailureKindV1, AgentRuntimeTargetFailureV1, AgentSpawnJournalReceiptV1,
    AgentSpawnPlanV1,
};
use sha2::{Digest, Sha256};

impl SqliteDomainStore {
    /// Take the same operation locks as wake and recovery before the launch.
    /// Include sleeping Chats as a wake can race this lookup.
    pub async fn chats_on_resume(
        &self,
        plan: &AgentSpawnPlanV1,
    ) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
        chats(&self.pool, plan).await
    }

    /// An older backend could commit a resume without closing the Chat. Use
    /// the launch event's time, never the last update of a replayed receipt.
    pub async fn reconcile_chat_wake(
        &self,
        step: &AgentRuntimeTransitionRecordV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        let Some(AgentRuntimeDeferredTargetV1::Requested {
            requested_at_ms, ..
        }) = &step.deferred_target
        else {
            return Ok(false);
        };
        let Some(conversation) = step.intent.provider_conversation_ref.as_option() else {
            return Ok(false);
        };
        let operation = sqlx::query_scalar::<_, String>(
            "SELECT r.operation_id FROM agent_spawn_receipts r
             JOIN agent_spawn_events e ON e.operation_id = r.operation_id
             WHERE r.updated_at_ms > ?1 AND e.recorded_at_ms > ?1
               AND r.planned_agent_id != ?2
               AND CASE WHEN json_valid(r.receipt_json) THEN
                 json_extract(r.receipt_json, '$.plan.request.providerConversationRef') = ?3
                 AND json_extract(r.receipt_json, '$.plan.request.providerId') = ?4 END
               AND CASE WHEN json_valid(e.body_json) THEN
                 json_extract(e.body_json, '$.kind') = 'stage_committed'
                 AND json_extract(e.body_json, '$.evidence.stage') = 'runtime_launch' END
             ORDER BY e.recorded_at_ms DESC LIMIT 1",
        )
        .bind(requested_at_ms)
        .bind(step.intent.source.agent_id.as_str())
        .bind(conversation)
        .bind(step.intent.target_provider_id().as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|error| map_sqlx("find_resumed_conversation", error))?;
        let Some(operation) = operation else {
            return Ok(false);
        };
        let operation = OperationIdV1::new(operation)
            .map_err(|error| crate::error::corrupt_identifier("resume operation", error))?;
        let mut transaction = self
            .begin_immediate_with_retry("end_continued_wake")
            .await?;
        let result = async {
            let Some(receipt) =
                crate::agent_spawn::validated_receipt_by_operation(&mut transaction, &operation)
                    .await?
            else {
                return Ok(false);
            };
            let agent = &step.intent.source.agent_id;
            if active_transition_on(&mut transaction, agent)
                .await?
                .as_ref()
                != Some(step)
            {
                return Err(identity_conflict(
                    "agent_runtime_transition",
                    agent.as_str(),
                    "wake changed during recovery",
                ));
            }
            end_wake(&mut transaction, &receipt, step.clone()).await
        }
        .await;
        crate::session_checkout::commit_or_rollback(transaction, "end_continued_wake", result).await
    }
}

async fn chats<'a>(
    connection: impl sqlx::Executor<'a, Database = sqlx::Sqlite>,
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
    let failed = |error| map_sqlx("end_continued_wake", error);
    for agent in chats(&mut *connection, &receipt.plan).await? {
        // The terminal is running. An unreadable or newer Chat journal must
        // never take its launch record with it when we undo this one close.
        sqlx::query("SAVEPOINT continued_chat")
            .execute(&mut *connection)
            .await
            .map_err(failed)?;
        let result = async {
            if let Some(step) = active_transition_on(connection, &agent).await? {
                end_wake(connection, receipt, step).await?;
            }
            Ok::<_, DomainStoreErrorV1>(())
        }
        .await;
        if result.is_err() {
            log::warn!("Left the wake of agent {agent} for recovery after a conversation resume");
            sqlx::query("ROLLBACK TO continued_chat")
                .execute(&mut *connection)
                .await
                .map_err(failed)?;
        }
        sqlx::query("RELEASE continued_chat")
            .execute(&mut *connection)
            .await
            .map_err(failed)?;
    }
    Ok(())
}

async fn end_wake(
    connection: &mut SqliteConnection,
    receipt: &AgentSpawnJournalReceiptV1,
    step: AgentRuntimeTransitionRecordV1,
) -> Result<bool, DomainStoreErrorV1> {
    let agent = &step.intent.source.agent_id;
    if step.state != AgentRuntimeTransitionStateV1::SourceStopped
        || !matches!(
            step.deferred_target,
            Some(AgentRuntimeDeferredTargetV1::Requested { .. })
        )
        || step.intent.target_interaction_profile != AgentInteractionProfileV1::StructuredProtocol
        || step.intent.target_provider_id() != &receipt.plan.request.provider_id
        || step.intent.provider_conversation_ref != receipt.plan.request.provider_conversation_ref
        || effective_close_for_agent_on(connection, agent)
            .await?
            .is_some()
    {
        return Ok(false);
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
                    AgentRuntimeTargetFailureKindV1::TargetInvalid,
                    AgentRuntimeTransitionRecordV1::CONVERSATION_CONTINUED,
                )?,
                replacement_authority: AgentRuntimeReplacementAuthorityUpdateV1::PreserveExisting,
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
    crate::agent_runtime_close::advance_on(
        connection,
        &close,
        &AgentRuntimeCloseAdvanceRequestV1 {
            schema_version: close.schema_version,
            operation_id: close.intent.operation_id.clone(),
            expected_journal_revision: close.journal_revision,
            advance: AgentRuntimeCloseAdvanceV1::Stopped,
            advanced_at_ms: at,
        },
        None,
    )
    .await?;
    retire_step(connection, &parked, &receipt.operation_id).await?;
    Ok(true)
}

/// Ends a parked step for `successor`, which alone may hold what it held.
pub(super) async fn retire_step(
    connection: &mut SqliteConnection,
    parked: &AgentRuntimeTransitionRecordV1,
    successor: &OperationIdV1,
) -> Result<(), DomainStoreErrorV1> {
    let mut retired = parked.clone();
    retired.state = AgentRuntimeTransitionStateV1::Superseded;
    retired.replacement_authority = None;
    retired.replacement_workspace = None;
    retired.superseded_by_operation_id = Some(successor.clone());
    retired.journal_revision += 1;
    retired.validate()?;
    update_transition(connection, parked, &retired).await
}
