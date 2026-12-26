//! The delegate request as it was recorded, for a start that goes on later
//! without its caller (#3460).

use dure_app::{
    ContributionIdV2, DelegateOnceTaskSpecV1, RuntimeKindIdV1, WorkflowCoordinatorBindingV1,
};

use super::*;

/// The request of `dispatch_id` and its receipt. Refuses one whose rows don't
/// make the request that was digested when it was recorded.
pub(crate) async fn read(
    pool: &SqlitePool,
    dispatch_id: &DispatchIdV1,
) -> Result<Option<(DelegateOnceRequestV1, DelegateOnceReceiptV1)>, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("read_delegate_once_request", error))?;
    let row = sqlx::query(
        "SELECT receipt.idempotency_key, receipt.request_digest, run.contribution_id,
            run.coordinator_agent_id, run.coordinator_session_id,
            run.coordinator_binding_generation, run.created_at_ms, task.schema_version,
            task.summary, task.instructions, dispatch.provider_id, dispatch.runtime_kind_id,
            dispatch.target_reference
         FROM workflow_delegate_once_receipts AS receipt
         JOIN workflow_runs AS run ON run.run_id = receipt.run_id
         JOIN workflow_tasks AS task ON task.task_id = receipt.task_id
         JOIN workflow_dispatches AS dispatch ON dispatch.dispatch_id = receipt.dispatch_id
         WHERE receipt.dispatch_id = ?1",
    )
    .bind(dispatch_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_delegate_once_request", error))?;
    let Some(row) = row else {
        return Ok(None);
    };
    let text = |column: &str| row.get::<String, _>(column);
    let request = DelegateOnceRequestV1 {
        schema_version: u16::try_from(row.get::<i64, _>("schema_version"))
            .map_err(|_| corrupt_link("delegate_once schema version is invalid"))?,
        contribution_id: ContributionIdV2::new(text("contribution_id"))
            .map_err(|error| corrupt_identifier("delegate_once contribution", error))?,
        coordinator: WorkflowCoordinatorBindingV1 {
            agent_id: AgentIdV1::new(text("coordinator_agent_id"))
                .map_err(|error| corrupt_identifier("delegate_once coordinator", error))?,
            session_id: text("coordinator_session_id"),
            binding_generation: row.get("coordinator_binding_generation"),
        },
        task: DelegateOnceTaskSpecV1 {
            summary: text("summary"),
            instructions: text("instructions"),
        },
        provider_id: ProviderIdV1::new(text("provider_id"))
            .map_err(|error| corrupt_identifier("delegate_once provider", error))?,
        runtime_kind_id: RuntimeKindIdV1::new(text("runtime_kind_id"))
            .map_err(|error| corrupt_identifier("delegate_once runtime", error))?,
        target_reference: text("target_reference"),
        idempotency_key: text("idempotency_key"),
        created_at_ms: row.get("created_at_ms"),
    };
    let prepared = prepare_delegate_once(&request)
        .map_err(|_| corrupt_link("delegate_once rows make no valid request"))?;
    if prepared.request_digest != text("request_digest")
        || prepared.receipt.dispatch_id != *dispatch_id
    {
        return Err(corrupt_link(
            "delegate_once rows don't match the digest of their request",
        ));
    }
    let receipt = receipt_for_dispatch(&mut connection, dispatch_id).await?;
    Ok(Some((request, receipt)))
}

impl crate::SqliteDomainStore {
    pub async fn delegate_once_request(
        &self,
        dispatch_id: &DispatchIdV1,
    ) -> Result<Option<(DelegateOnceRequestV1, DelegateOnceReceiptV1)>, DomainStoreErrorV1> {
        read(&self.pool, dispatch_id).await
    }
}
