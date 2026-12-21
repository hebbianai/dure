use std::collections::BTreeSet;

use dure_app::{
    AgentIdV1, AgentInteractionProfileV1, AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1,
    AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStateV1, DomainStoreErrorV1,
    RuntimeKindIdV1, WorkflowSessionGenerationV1,
};
use sqlx::{Row, SqliteConnection, SqlitePool};

use crate::agent_runtime_transition::{
    runtime_generation_authority_converges_from, selection_on, transition_on,
};
use crate::checkpoint_bindings::authority_for_exact_session_on;
use crate::error::{corrupt_row, identity_conflict, map_sqlx};
use crate::orchestration::{
    OrchestrationDispatchGenerationV1, OrchestrationDispatchSessionRebindMutationV1,
    OrchestrationDispatchSessionRebindReceiptV1, rebind_dispatch_session_on,
    reconcile_dispatch_session_on, reporting_runtime_authority_for_exact_dispatch_on,
};
use crate::schema::{begin_immediate, finish_transaction};

pub(crate) async fn rebind_committed_transition_on(
    connection: &mut SqliteConnection,
    record: &AgentRuntimeTransitionRecordV1,
    target_started_at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let Some(request) =
        OrchestrationDispatchSessionRebindMutationV1::from_committed_native_runtime_transition(
            record,
            record.updated_at_ms,
        )?
    else {
        return Ok(());
    };
    fold_fresh_target_dispatch_on(connection, record, &request, target_started_at_ms).await?;
    rebind_dispatch_session_on(connection, &request).await?;
    Ok(())
}

/// If the new target session registered its own empty inbox Dispatch after
/// `target_started` while the source session still holds an active Dispatch,
/// end that unused fresh Dispatch in the same commit transaction so the
/// source's Dispatch (and its unacknowledged messages) can rebind onto the
/// target session (#3243).
async fn fold_fresh_target_dispatch_on(
    connection: &mut SqliteConnection,
    record: &AgentRuntimeTransitionRecordV1,
    request: &OrchestrationDispatchSessionRebindMutationV1,
    target_started_at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let Some(AgentRuntimeBindingAuthorityV1::NativeCli {
        authority: target_authority,
    }) = record.target_authority.as_ref()
    else {
        return Ok(());
    };
    let source = request.source();
    let source_has_active: i64 = sqlx::query_scalar(
        r#"
        SELECT EXISTS (
            SELECT 1
            FROM workflow_dispatch_launches AS launch
            JOIN workflow_dispatches AS dispatch ON dispatch.dispatch_id = launch.dispatch_id
            WHERE dispatch.state = 'starting'
              AND launch.state = 'active'
              AND launch.delivery_mode = 'durable_inbox'
              AND launch.session_id = ?1
              AND launch.workspace_id = ?2
              AND launch.provider_id = ?3
              AND launch.runner_principal = ?4
              AND launch.runner_instance = ?5
              AND launch.channel_epoch = ?6
              AND launch.host_instance_id = ?7
              AND launch.terminal_epoch = ?8
        )
        "#,
    )
    .bind(&source.session_id)
    .bind(&source.workspace_id)
    .bind(source.provider_id.as_str())
    .bind(&source.runner_principal)
    .bind(&source.runner_instance)
    .bind(&source.channel_epoch)
    .bind(&source.host_instance_id)
    .bind(&source.terminal_epoch)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("check_source_active_dispatch", error))?;
    if source_has_active == 0 {
        return Ok(());
    }

    let target = request.target();
    let target_rows = sqlx::query(
        r#"
        SELECT
            dispatch.dispatch_id,
            dispatch.task_id,
            dispatch.runtime_kind_id,
            dispatch.created_at_ms,
            dispatch.completion_result,
            task.state AS task_state,
            run.coordinator_agent_id,
            run.coordinator_binding_generation
        FROM workflow_dispatch_launches AS launch
        JOIN workflow_dispatches AS dispatch ON dispatch.dispatch_id = launch.dispatch_id
        JOIN workflow_tasks AS task ON task.task_id = dispatch.task_id
        JOIN workflow_runs AS run ON run.run_id = task.run_id
        WHERE dispatch.state = 'starting'
          AND launch.state = 'active'
          AND launch.delivery_mode = 'durable_inbox'
          AND launch.session_id = ?1
          AND launch.workspace_id = ?2
          AND launch.provider_id = ?3
          AND launch.runner_principal = ?4
          AND launch.runner_instance = ?5
          AND launch.channel_epoch = ?6
          AND launch.host_instance_id = ?7
          AND launch.terminal_epoch = ?8
        "#,
    )
    .bind(&target.session_id)
    .bind(&target.workspace_id)
    .bind(target.provider_id.as_str())
    .bind(&target.runner_principal)
    .bind(&target.runner_instance)
    .bind(&target.channel_epoch)
    .bind(&target.host_instance_id)
    .bind(&target.terminal_epoch)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_target_active_dispatch", error))?;
    if target_rows.len() != 1 {
        return Ok(());
    }

    let row = &target_rows[0];
    let dispatch_id: String = row
        .try_get("dispatch_id")
        .map_err(|error| corrupt_row("workflow_dispatches", error))?;
    let task_id: String = row
        .try_get("task_id")
        .map_err(|error| corrupt_row("workflow_dispatches", error))?;
    let runtime_kind_id: String = row
        .try_get("runtime_kind_id")
        .map_err(|error| corrupt_row("workflow_dispatches", error))?;
    let created_at_ms: i64 = row
        .try_get("created_at_ms")
        .map_err(|error| corrupt_row("workflow_dispatches", error))?;
    let completion_result: Option<String> = row
        .try_get("completion_result")
        .map_err(|error| corrupt_row("workflow_dispatches", error))?;
    let task_state: String = row
        .try_get("task_state")
        .map_err(|error| corrupt_row("workflow_tasks", error))?;
    let coordinator_agent_id: String = row
        .try_get("coordinator_agent_id")
        .map_err(|error| corrupt_row("workflow_runs", error))?;
    let coordinator_binding_generation: i64 = row
        .try_get("coordinator_binding_generation")
        .map_err(|error| corrupt_row("workflow_runs", error))?;

    if coordinator_agent_id != record.intent.source.agent_id.as_str()
        || runtime_kind_id != target_authority.binding.runtime_kind_id.as_str()
        || coordinator_binding_generation > target_authority.binding.binding_generation
        || created_at_ms <= target_started_at_ms
        || completion_result.is_some()
        || task_state != "dispatched"
    {
        return Ok(());
    }

    let has_blocking_rows: i64 = sqlx::query_scalar(
        r#"
        SELECT EXISTS (
            SELECT 1 FROM workflow_delegate_once_receipts WHERE dispatch_id = ?1
            UNION ALL
            SELECT 1 FROM workflow_dispatches WHERE task_id = ?2 AND dispatch_id != ?1
            UNION ALL
            SELECT 1 FROM workflow_interactions WHERE dispatch_id = ?1
        )
        "#,
    )
    .bind(&dispatch_id)
    .bind(&task_id)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("check_fresh_target_dispatch_usage", error))?;
    if has_blocking_rows != 0 {
        return Ok(());
    }

    let authority_row = sqlx::query(
        r#"
        SELECT
            authority_key,
            revision,
            blocked_by,
            deadline_json,
            worker_endpoint_json,
            coordinator_grant_json,
            created_at_ms
        FROM workflow_interaction_authorities
        WHERE dispatch_id = ?1
        "#,
    )
    .bind(&dispatch_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_fresh_target_dispatch_authority", error))?;
    if let Some(authority_row) = authority_row {
        let authority_key: String = authority_row
            .try_get("authority_key")
            .map_err(|error| corrupt_row("workflow_interaction_authorities", error))?;
        let revision: i64 = authority_row
            .try_get("revision")
            .map_err(|error| corrupt_row("workflow_interaction_authorities", error))?;
        let blocked_by: Option<String> = authority_row
            .try_get("blocked_by")
            .map_err(|error| corrupt_row("workflow_interaction_authorities", error))?;
        let deadline_json: Option<String> = authority_row
            .try_get("deadline_json")
            .map_err(|error| corrupt_row("workflow_interaction_authorities", error))?;
        let worker_endpoint_json: String = authority_row
            .try_get("worker_endpoint_json")
            .map_err(|error| corrupt_row("workflow_interaction_authorities", error))?;
        let coordinator_grant_json: String = authority_row
            .try_get("coordinator_grant_json")
            .map_err(|error| corrupt_row("workflow_interaction_authorities", error))?;
        let authority_created_at_ms: i64 = authority_row
            .try_get("created_at_ms")
            .map_err(|error| corrupt_row("workflow_interaction_authorities", error))?;
        if revision != 1 || blocked_by.is_some() || authority_created_at_ms <= target_started_at_ms
        {
            return Ok(());
        }
        if deadline_json.as_deref().is_some_and(|raw| {
            serde_json::from_str::<serde_json::Value>(raw)
                .ok()
                .and_then(|value| value.get("overdueEventCursor").cloned())
                .is_some_and(|cursor| !cursor.is_null())
        }) {
            return Ok(());
        }
        let worker_endpoint: serde_json::Value = match serde_json::from_str(&worker_endpoint_json) {
            Ok(value) => value,
            Err(_) => return Ok(()),
        };
        let coordinator_grant: serde_json::Value =
            match serde_json::from_str(&coordinator_grant_json) {
                Ok(value) => value,
                Err(_) => return Ok(()),
            };
        let Some(worker_participant) = worker_endpoint
            .get("participant")
            .and_then(serde_json::Value::as_str)
        else {
            return Ok(());
        };
        let Some(worker_endpoint_ref) = worker_endpoint
            .get("endpointRef")
            .and_then(serde_json::Value::as_str)
        else {
            return Ok(());
        };
        let Some(coordinator_participant) = coordinator_grant
            .get("participant")
            .and_then(serde_json::Value::as_str)
        else {
            return Ok(());
        };

        let dispatch_used: i64 = sqlx::query_scalar(
            r#"
            SELECT EXISTS (
                SELECT 1
                FROM workflow_interaction_events AS event
                WHERE event.authority_key = ?1
                  AND (
                      json_valid(event.event_json) != 1
                      OR json_extract(event.event_json, '$.target.dispatchId') = ?2
                  )
                UNION ALL
                SELECT 1
                FROM workflow_interaction_deliveries AS delivery
                LEFT JOIN workflow_interaction_events AS event
                  ON event.authority_key = delivery.authority_key
                 AND event.cursor = delivery.event_cursor
                WHERE delivery.authority_key = ?1
                  AND (
                      event.cursor IS NULL
                      OR json_valid(event.event_json) != 1
                      OR json_extract(event.event_json, '$.target.dispatchId') = ?2
                      OR json_extract(delivery.delivery_json, '$.receipt.participant') IN (?3, ?4)
                  )
                UNION ALL
                SELECT 1
                FROM workflow_interaction_acknowledgements
                WHERE authority_key = ?1
                  AND (
                      instr(operation_key, ?3) > 0
                      OR instr(operation_key, ?4) > 0
                      OR instr(operation_key, ?5) > 0
                  )
                UNION ALL
                SELECT 1
                FROM workflow_interaction_idempotency
                WHERE authority_key = ?1
                  AND instr(operation_key, ?2) > 0
            )
            "#,
        )
        .bind(&authority_key)
        .bind(&dispatch_id)
        .bind(worker_participant)
        .bind(coordinator_participant)
        .bind(worker_endpoint_ref)
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("check_fresh_target_authority_usage", error))?;
        if dispatch_used != 0 {
            return Ok(());
        }
    }

    let ended_dispatch = sqlx::query(
        r#"
        UPDATE workflow_dispatches
        SET state = 'completed', updated_at_ms = MAX(updated_at_ms, ?1)
        WHERE dispatch_id = ?2
          AND state = 'starting'
          AND completion_result IS NULL
        "#,
    )
    .bind(record.updated_at_ms)
    .bind(&dispatch_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("fold_fresh_target_dispatch", error))?;
    if ended_dispatch.rows_affected() != 1 {
        return Err(identity_conflict(
            "orchestration_session_fence",
            &dispatch_id,
            "the fresh target Dispatch changed before commit",
        ));
    }
    let ended_task = sqlx::query(
        r#"
        UPDATE workflow_tasks
        SET state = 'completed', updated_at_ms = MAX(updated_at_ms, ?1)
        WHERE task_id = ?2
          AND state = 'dispatched'
        "#,
    )
    .bind(record.updated_at_ms)
    .bind(&task_id)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("fold_fresh_target_task", error))?;
    if ended_task.rows_affected() != 1 {
        return Err(identity_conflict(
            "orchestration_session_fence",
            &task_id,
            "the fresh target Task changed before commit",
        ));
    }
    Ok(())
}

pub(crate) async fn reconcile_committed_transition_chain(
    pool: &SqlitePool,
    expected_agent_id: &AgentIdV1,
    exact: &OrchestrationDispatchGenerationV1,
    source: &WorkflowSessionGenerationV1,
    target: &WorkflowSessionGenerationV1,
    reconciled_at_ms: i64,
) -> Result<Option<OrchestrationDispatchSessionRebindReceiptV1>, DomainStoreErrorV1> {
    source.validate()?;
    target.validate()?;
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("reconcile_runtime_transition_dispatch", error))?;
    begin_immediate(&mut connection, "reconcile_runtime_transition_dispatch").await?;
    let result = reconcile_committed_transition_chain_on(
        &mut connection,
        expected_agent_id,
        exact,
        source,
        target,
        reconciled_at_ms,
    )
    .await;
    finish_transaction(
        &mut connection,
        "reconcile_runtime_transition_dispatch",
        result,
    )
    .await
}

async fn reconcile_committed_transition_chain_on(
    connection: &mut SqliteConnection,
    expected_agent_id: &AgentIdV1,
    exact: &OrchestrationDispatchGenerationV1,
    source: &WorkflowSessionGenerationV1,
    target: &WorkflowSessionGenerationV1,
    reconciled_at_ms: i64,
) -> Result<Option<OrchestrationDispatchSessionRebindReceiptV1>, DomainStoreErrorV1> {
    let Some(reporting_authority) = reporting_runtime_authority_for_exact_dispatch_on(
        connection,
        exact,
        Some(expected_agent_id),
    )
    .await?
    else {
        return Ok(None);
    };
    let runtime_kind_id = reporting_authority.runtime_kind_id;
    let Some((selection, mut expected_authority)) = current_native_selection_for_target_on(
        connection,
        target,
        &runtime_kind_id,
        expected_agent_id,
    )
    .await?
    else {
        return Ok(None);
    };
    let Some(mut operation_id) = selection.selected_by_operation_id.clone() else {
        return Ok(None);
    };
    let mut expected_selection = selection;
    let mut expected_target = target.clone();
    let mut reversed = Vec::new();
    let mut visited = BTreeSet::new();

    loop {
        if !visited.insert(operation_id.clone()) {
            return Err(identity_conflict(
                "agent runtime transition",
                operation_id.as_str(),
                "the committed runtime transition lineage contains a cycle",
            ));
        }
        let Some(record) = transition_on(connection, &operation_id).await? else {
            return Ok(None);
        };
        if record.state != AgentRuntimeTransitionStateV1::Committed
            || record.intent.target_selection_at(record.updated_at_ms)? != expected_selection
            || record.target_authority.as_ref().is_none_or(|authority| {
                !runtime_generation_authority_converges_from(authority, &expected_authority)
            })
        {
            return Err(identity_conflict(
                "agent runtime transition",
                operation_id.as_str(),
                "the selected transition does not commit the expected runtime selection",
            ));
        }
        let Some(request) =
            OrchestrationDispatchSessionRebindMutationV1::from_committed_native_runtime_transition(
                &record,
                reconciled_at_ms,
            )?
        else {
            return Ok(None);
        };
        if request.target() != &expected_target {
            return Err(identity_conflict(
                "agent runtime transition",
                operation_id.as_str(),
                "the committed native authority does not match the expected reporting target",
            ));
        }
        expected_target = request.source().clone();
        reversed.push(request);
        if &expected_target == source {
            break;
        }
        let Some(predecessor_operation_id) = record.intent.source.selected_by_operation_id.clone()
        else {
            return Ok(None);
        };
        expected_selection = record.intent.source;
        expected_authority = record.intent.source_authority;
        operation_id = predecessor_operation_id;
    }

    reversed.reverse();
    let mut requests = reversed.into_iter();
    let Some(mut request) = requests.next() else {
        return Ok(None);
    };
    for successor in requests {
        request = request.append_verified_native_successor(successor)?;
    }
    reconcile_dispatch_session_on(connection, &request, exact)
        .await
        .map(Some)
}

async fn current_native_selection_for_target_on(
    connection: &mut SqliteConnection,
    target: &WorkflowSessionGenerationV1,
    runtime_kind_id: &RuntimeKindIdV1,
    expected_agent_id: &AgentIdV1,
) -> Result<Option<(AgentRuntimeSelectionV1, AgentRuntimeBindingAuthorityV1)>, DomainStoreErrorV1> {
    let Some(authority) =
        authority_for_exact_session_on(connection, target, runtime_kind_id).await?
    else {
        return Ok(None);
    };
    let agent_id = authority.binding.agent_id.clone();
    if &agent_id != expected_agent_id {
        return Err(identity_conflict(
            "agent runtime authority",
            expected_agent_id.as_str(),
            "the reporting target belongs to another Agent",
        ));
    }
    let Some(selection) = selection_on(connection, &agent_id).await? else {
        return Ok(None);
    };
    if selection.interaction_profile != AgentInteractionProfileV1::NativeCli
        || selection.provider_id != target.provider_id
    {
        return Ok(None);
    }
    Ok(Some((
        selection,
        AgentRuntimeBindingAuthorityV1::NativeCli { authority },
    )))
}

#[cfg(test)]
mod fold_tests {
    use agent_orchestration::contract::{
        DispatchContextReceipt, InteractionDraft, InteractionDraftCommon, OpenInteractionRequest,
        ReadEventsRequest,
    };
    use agent_orchestration::domain::{
        Audience, AudienceGrant, AuthorityScope, CapabilityRef, DispatchId, DispatchState,
        EventCursor, Generation, INTERACTION_SCHEMA_VERSION, IntegrationCapabilityReceipt,
        InteractionId, InteractionTarget, MembershipRef, MessagePurpose, ParticipantRef, Revision,
        RoleRef, RunId, TaskId, WorkerEndpointFence, WorkerEndpointRef, WorkspaceId,
    };
    use dure_app::{
        AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
        AgentCheckpointBindingAuthorityV1, AgentExecutionProfileV1, AgentIdV1,
        AgentInteractionProfileV1, AgentProviderConversationPlanV1, AgentRecordV1,
        AgentRuntimeBindingAuthorityV1, AgentRuntimeSelectionV1, AgentRuntimeSourceStopPolicyV1,
        AgentRuntimeTransitionAdvanceRequestV1, AgentRuntimeTransitionAdvanceV1,
        AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionStateV1, AgentRuntimeTransitionStore,
        DomainStore, DomainStoreErrorV1, OperationIdV1, ProjectIdV1, ProjectRecordV1, ProviderIdV1,
        ProviderPermissionModeV1, RuntimeKindIdV1, SessionBindingRecordV1,
        WorkflowSessionGenerationV1, WorkspaceIdV1, WorkspaceRecordV1,
        agent_runtime_native_launch_identity_v1,
    };

    use crate::SqliteDomainStore;
    use crate::orchestration::{
        OrchestrationDispatchContextRequestV1, OrchestrationDispatchContextResolutionV1,
        session_identity as orchestration_session_identity,
    };

    struct TransitionFixture {
        store: SqliteDomainStore,
        agent_id: AgentIdV1,
        operation_id: OperationIdV1,
        source_session: WorkflowSessionGenerationV1,
        target_session: WorkflowSessionGenerationV1,
        target_started_at_ms: i64,
        source_context: DispatchContextReceipt,
    }

    fn session_generation(session_id: &str) -> WorkflowSessionGenerationV1 {
        WorkflowSessionGenerationV1 {
            session_id: session_id.into(),
            workspace_id: "workspace-1".into(),
            provider_id: ProviderIdV1::new("provider.claude").unwrap(),
            runner_principal: "principal-1".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: "channel-1".into(),
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-1".into(),
        }
    }

    fn capability(value: &str) -> CapabilityRef {
        CapabilityRef::new(value).unwrap()
    }

    async fn insert_inbox_dispatch(
        store: &SqliteDomainStore,
        suffix: &str,
        agent_id: &str,
        binding_generation: i64,
        session: &WorkflowSessionGenerationV1,
        created_at_ms: i64,
    ) -> DispatchContextReceipt {
        let run_id = format!("run-{suffix}");
        let task_id = format!("task-{suffix}");
        let dispatch_id = format!("dispatch-{suffix}");
        {
            let mut conn = store.pool.acquire().await.unwrap();
            sqlx::query(
                "INSERT INTO workflow_runs (run_id, contribution_id, coordinator_agent_id, coordinator_session_id, coordinator_binding_generation, created_at_ms) \
                 VALUES (?1, 'contrib-1', ?2, ?3, ?4, ?5)",
            )
            .bind(&run_id)
            .bind(agent_id)
            .bind(&session.session_id)
            .bind(binding_generation)
            .bind(created_at_ms)
            .execute(&mut *conn)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO workflow_tasks (task_id, run_id, schema_version, summary, instructions, state, created_at_ms, updated_at_ms) \
                 VALUES (?1, ?2, 1, 'summary', 'instructions', 'dispatched', ?3, ?3)",
            )
            .bind(&task_id)
            .bind(&run_id)
            .bind(created_at_ms)
            .execute(&mut *conn)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO workflow_dispatches (dispatch_id, task_id, provider_id, runtime_kind_id, target_reference, generation, state, completion_result, created_at_ms, updated_at_ms) \
                 VALUES (?1, ?2, 'provider.claude', 'hmux.native', 'target-ref', 1, 'starting', NULL, ?3, ?3)",
            )
            .bind(&dispatch_id)
            .bind(&task_id)
            .bind(created_at_ms)
            .execute(&mut *conn)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO workflow_dispatch_launches (dispatch_id, launch_idempotency_key, delivery_mode, state, session_id, workspace_id, provider_id, runner_principal, runner_instance, channel_epoch, host_instance_id, terminal_epoch, start_error_code, prompt_delivery_idempotency_key, prompt_delivery_state, prompt_delivery_evidence_json, prompt_delivery_error_code, updated_at_ms) \
                 VALUES (?1, ?2, 'durable_inbox', 'active', ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, NULL, NULL, NULL, NULL, ?11)",
            )
            .bind(&dispatch_id)
            .bind(format!("run:{dispatch_id}"))
            .bind(&session.session_id)
            .bind(&session.workspace_id)
            .bind(session.provider_id.as_str())
            .bind(&session.runner_principal)
            .bind(&session.runner_instance)
            .bind(&session.channel_epoch)
            .bind(&session.host_instance_id)
            .bind(&session.terminal_epoch)
            .bind(created_at_ms)
            .execute(&mut *conn)
            .await
            .unwrap();
        }
        let target = InteractionTarget {
            authority: AuthorityScope {
                workspace_id: WorkspaceId::new("workspace-1").unwrap(),
                tenant_ref: None,
            },
            run_id: RunId::new(&run_id).unwrap(),
            task_id: TaskId::new(&task_id).unwrap(),
            dispatch_id: DispatchId::new(&dispatch_id).unwrap(),
            generation: Generation::new(1).unwrap(),
        };
        let integration_receipt: IntegrationCapabilityReceipt =
            serde_json::from_value(serde_json::json!({
                "installRootRef": "install-root-fixture",
                "version": "fixture-v1",
                "digest": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "channel": "test",
                "capabilities": ["event_cursor_v1", "idempotent_delivery_receipt_v1"]
            }))
            .unwrap();
        let worker_delivery = capability(&format!("capability-worker-delivery-{suffix}"));
        let worker_ack = capability(&format!("capability-worker-ack-{suffix}"));
        let coord_delivery = capability(&format!("capability-coord-delivery-{suffix}"));
        let coord_reply = capability(&format!("capability-coord-reply-{suffix}"));
        let proposal = DispatchContextReceipt {
            schema_version: INTERACTION_SCHEMA_VERSION,
            target: target.clone(),
            dispatch_revision: Revision::INITIAL,
            dispatch_state: DispatchState::Active,
            successor_required: false,
            participant: ParticipantRef::new(format!("participant-worker-{suffix}")).unwrap(),
            interaction_capability: capability(&format!("capability-interaction-{suffix}")),
            completion_capability: capability(&format!("capability-completion-{suffix}")),
            delivery_capability: worker_delivery.clone(),
            acknowledgement_capability: worker_ack.clone(),
            wake_capability: Some(capability(&format!("capability-worker-wake-{suffix}"))),
            endpoint_fence: WorkerEndpointFence {
                endpoint_ref: WorkerEndpointRef::new(format!("endpoint-worker-{suffix}")).unwrap(),
                session_identity: orchestration_session_identity(session).unwrap(),
                generation: target.generation,
                delivery_capability: worker_delivery,
                acknowledgement_capability: worker_ack,
            },
            coordinator_grant: AudienceGrant {
                membership_ref: MembershipRef::new(format!("membership-coord-{suffix}")).unwrap(),
                participant: ParticipantRef::new(format!("participant-coord-{suffix}")).unwrap(),
                roles: vec![RoleRef::new("role.coordinator").unwrap()],
                capabilities: vec![coord_delivery.clone(), coord_reply.clone()],
                delivery_capability: coord_delivery,
            },
            coordinator_reply_capability: coord_reply,
            integration_receipt: integration_receipt.clone(),
        };
        store
            .negotiate_orchestration_dispatch_context(
                &OrchestrationDispatchContextRequestV1 {
                    schema_version: INTERACTION_SCHEMA_VERSION,
                    target,
                    session: session.clone(),
                    integration_receipt,
                    idempotency_key: format!("bind-context-{suffix}"),
                    resolved_at_ms: created_at_ms,
                },
                &proposal,
            )
            .await
            .unwrap()
    }

    async fn send_message_to_dispatch(
        store: &SqliteDomainStore,
        context: &DispatchContextReceipt,
        id: &str,
        created_at_ms: i64,
    ) {
        let worker_grant = AudienceGrant {
            membership_ref: MembershipRef::new(format!("membership-worker-{id}")).unwrap(),
            participant: context.participant.clone(),
            roles: vec![RoleRef::new("role.worker").unwrap()],
            capabilities: vec![context.delivery_capability.clone()],
            delivery_capability: context.delivery_capability.clone(),
        };
        store
            .interaction_service()
            .open(OpenInteractionRequest {
                schema_version: INTERACTION_SCHEMA_VERSION,
                idempotency_key: format!("open-{id}"),
                write_capability: context.interaction_capability.clone(),
                expected_dispatch_revision: context.dispatch_revision,
                opened_at_ms: created_at_ms,
                interaction: InteractionDraft::Message {
                    common: InteractionDraftCommon {
                        id: InteractionId::new(format!("interaction-{id}")).unwrap(),
                        target: context.target.clone(),
                        author: context.coordinator_grant.participant.clone(),
                        audience: Audience {
                            grants: vec![worker_grant],
                        },
                        title: "Pending work".into(),
                        description_markdown: "Please handle this message.".into(),
                    },
                    purpose: MessagePurpose::Update,
                },
                sender: None,
            })
            .await
            .unwrap();
    }

    async fn setup_target_started_transition(root: &std::path::Path) -> TransitionFixture {
        let store = SqliteDomainStore::open(root.join("application-state.sqlite3"))
            .await
            .unwrap();
        let project_id = ProjectIdV1::new("project-1").unwrap();
        let workspace_id = WorkspaceIdV1::new("workspace-1").unwrap();
        let agent_id = AgentIdV1::new("agent-1").unwrap();
        let provider_id = ProviderIdV1::new("provider.claude").unwrap();
        let runtime_kind_id = RuntimeKindIdV1::new("hmux.native").unwrap();
        store
            .upsert_project(&ProjectRecordV1 {
                project_id: project_id.clone(),
                display_name: "Project".into(),
                root_path: root.to_string_lossy().into_owned(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&WorkspaceRecordV1 {
                workspace_id: workspace_id.clone(),
                project_id,
                root_path: root.to_string_lossy().into_owned(),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id: workspace_id.clone(),
                provider_id: provider_id.clone(),
                display_name: "Agent".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();

        let source_session = session_generation("managed_rehost_source");
        let source_authority = AgentCheckpointBindingAuthorityV1 {
            schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
            binding: SessionBindingRecordV1 {
                agent_id: agent_id.clone(),
                runtime_kind_id,
                session_id: source_session.session_id.clone(),
                provider_conversation_id: Some("conv-1".into()),
                credential_reference_id: None,
                binding_generation: 1,
                bound_at_ms: 10,
            },
            runtime_workspace_id: workspace_id.as_str().to_owned(),
            runner_principal: source_session.runner_principal.clone(),
            runner_instance: source_session.runner_instance.clone(),
            channel_epoch: source_session.channel_epoch.clone(),
            host_instance_id: source_session.host_instance_id.clone(),
            terminal_epoch: source_session.terminal_epoch.clone(),
            updated_at_ms: 10,
        };
        store
            .upsert_agent_checkpoint_binding_authority(&source_authority)
            .await
            .unwrap();
        let selection = AgentRuntimeSelectionV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: agent_id.clone(),
            provider_id: provider_id.clone(),
            interaction_profile: AgentInteractionProfileV1::NativeCli,
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        };
        store
            .initialize_agent_runtime_selection(&selection)
            .await
            .unwrap();

        let source_context =
            insert_inbox_dispatch(&store, "source", agent_id.as_str(), 1, &source_session, 50)
                .await;
        send_message_to_dispatch(&store, &source_context, "source-msg-1", 60).await;

        let operation_id = OperationIdV1::new("op-rehost-3243").unwrap();
        let identity = agent_runtime_native_launch_identity_v1(&operation_id);
        let intent = AgentRuntimeTransitionIntentV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            operation_id: operation_id.clone(),
            idempotency_key: "key-rehost-3243".into(),
            source: selection,
            source_authority: AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: source_authority.clone(),
            },
            target_interaction_profile: AgentInteractionProfileV1::NativeCli,
            target_provider_id: None,
            target_execution_profile: AgentExecutionProfileV1::CredentialReference {
                reference_id: "account-b".into(),
                credential_generation: Some("gen-b".into()),
            },
            target_launch_selection: None,
            provider_conversation_ref: AgentProviderConversationPlanV1::resume("conv-1").unwrap(),
            source_stop_policy: AgentRuntimeSourceStopPolicyV1::Preserve,
            workspace_move: None,
            pending_scheduled_prompts: None,
            continues_turn_stopped_by: None,
            requested_at_ms: 100,
        };
        store.admit_agent_runtime_transition(&intent).await.unwrap();
        store
            .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
                operation_id: operation_id.clone(),
                expected_journal_revision: 1,
                advance: AgentRuntimeTransitionAdvanceV1::SourceStopped,
                advanced_at_ms: 150,
            })
            .await
            .unwrap();

        let target_session = session_generation(&identity.session_id);
        let target_authority = AgentCheckpointBindingAuthorityV1 {
            binding: SessionBindingRecordV1 {
                session_id: target_session.session_id.clone(),
                credential_reference_id: Some("account-b".into()),
                binding_generation: 2,
                bound_at_ms: 200,
                ..source_authority.binding.clone()
            },
            updated_at_ms: 200,
            ..source_authority
        };
        store
            .upsert_agent_checkpoint_binding_authority(&target_authority)
            .await
            .unwrap();
        let target_started_at_ms = 200;
        store
            .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
                operation_id: operation_id.clone(),
                expected_journal_revision: 2,
                advance: AgentRuntimeTransitionAdvanceV1::TargetStarted {
                    authority: Box::new(AgentRuntimeBindingAuthorityV1::NativeCli {
                        authority: target_authority,
                    }),
                    launch_idempotency_key: Some(identity.launch_idempotency_key),
                    workspace: None,
                },
                advanced_at_ms: target_started_at_ms,
            })
            .await
            .unwrap();

        TransitionFixture {
            store,
            agent_id,
            operation_id,
            source_session,
            target_session,
            target_started_at_ms,
            source_context,
        }
    }

    async fn commit(
        fixture: &TransitionFixture,
    ) -> Result<dure_app::AgentRuntimeTransitionRecordV1, DomainStoreErrorV1> {
        fixture
            .store
            .advance_agent_runtime_transition(&AgentRuntimeTransitionAdvanceRequestV1 {
                schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
                operation_id: fixture.operation_id.clone(),
                expected_journal_revision: 3,
                advance: AgentRuntimeTransitionAdvanceV1::Committed,
                advanced_at_ms: fixture.target_started_at_ms + 100,
            })
            .await
    }

    #[tokio::test]
    async fn commit_folds_fresh_target_dispatch_preserves_source_messages_and_replay_is_noop() {
        let root = tempfile::tempdir().unwrap();
        let fixture = setup_target_started_transition(root.path()).await;
        insert_inbox_dispatch(
            &fixture.store,
            "target",
            fixture.agent_id.as_str(),
            2,
            &fixture.target_session,
            fixture.target_started_at_ms + 31,
        )
        .await;

        let committed = commit(&fixture)
            .await
            .expect("commit must fold fresh dispatch");
        assert_eq!(committed.state, AgentRuntimeTransitionStateV1::Committed);

        let mut conn = fixture.store.pool.acquire().await.unwrap();
        let target_state: String = sqlx::query_scalar(
            "SELECT state FROM workflow_dispatches WHERE dispatch_id = 'dispatch-target'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(target_state, "completed");
        let target_task_state: String =
            sqlx::query_scalar("SELECT state FROM workflow_tasks WHERE task_id = 'task-target'")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        assert_eq!(target_task_state, "completed");
        drop(conn);

        // Source dispatch now resolves on target session and delivers its unacknowledged message.
        let batch = fixture
            .store
            .orchestration_dispatch_contexts_for_exact_sessions(std::slice::from_ref(
                &fixture.target_session,
            ))
            .await
            .unwrap();
        let OrchestrationDispatchContextResolutionV1::Found(rebound_context) = &batch[0].resolution
        else {
            panic!(
                "expected rebound source context on target session, got {:?}",
                batch[0].resolution
            );
        };
        assert_eq!(
            rebound_context.target.dispatch_id,
            fixture.source_context.target.dispatch_id
        );
        let events = fixture
            .store
            .interaction_service()
            .read_events(ReadEventsRequest {
                schema_version: INTERACTION_SCHEMA_VERSION,
                authority: rebound_context.target.authority.clone(),
                target: Some(rebound_context.target.clone()),
                participant: rebound_context.participant.clone(),
                endpoint_fence: Some(rebound_context.endpoint_fence.clone()),
                delivery_capability: rebound_context.delivery_capability.clone(),
                after: EventCursor::BEGINNING,
                limit: 10,
                acknowledgement: None,
                selection: None,
            })
            .await
            .unwrap();
        assert_eq!(events.events.len(), 1);

        // Repeated commit is a no-op.
        let replayed = commit(&fixture)
            .await
            .expect("repeated commit must be a no-op");
        assert_eq!(replayed, committed);
    }

    #[tokio::test]
    async fn commit_refuses_to_fold_target_dispatch_failing_any_guard() {
        for case in [
            "other_agent",
            "before_target_started",
            "has_message_and_delivery",
            "has_acknowledged_cursor",
            "has_completion_result",
        ] {
            let root = tempfile::tempdir().unwrap();
            let fixture = setup_target_started_transition(root.path()).await;
            let owner = if case == "other_agent" {
                let other_agent = AgentIdV1::new("other-agent").unwrap();
                fixture
                    .store
                    .upsert_agent(&AgentRecordV1 {
                        agent_id: other_agent.clone(),
                        workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                        provider_id: ProviderIdV1::new("provider.claude").unwrap(),
                        display_name: "Other".into(),
                        created_at_ms: 1,
                        updated_at_ms: 1,
                    })
                    .await
                    .unwrap();
                other_agent.as_str().to_owned()
            } else {
                fixture.agent_id.as_str().to_owned()
            };
            let created_at = if case == "before_target_started" {
                fixture.target_started_at_ms
            } else {
                fixture.target_started_at_ms + 31
            };
            let target_context = insert_inbox_dispatch(
                &fixture.store,
                "target",
                &owner,
                2,
                &fixture.target_session,
                created_at,
            )
            .await;

            match case {
                "has_message_and_delivery" => {
                    send_message_to_dispatch(
                        &fixture.store,
                        &target_context,
                        "target-msg-1",
                        created_at + 1,
                    )
                    .await;
                }
                "has_acknowledged_cursor" => {
                    let mut conn = fixture.store.pool.acquire().await.unwrap();
                    let authority_key: String = sqlx::query_scalar(
                        "SELECT authority_key FROM workflow_interaction_authorities WHERE dispatch_id = 'dispatch-target'",
                    )
                    .fetch_one(&mut *conn)
                    .await
                    .unwrap();
                    sqlx::query(
                        "INSERT INTO workflow_interaction_acknowledgements (authority_key, operation_key, fingerprint) VALUES (?1, ?2, 'fp-1')",
                    )
                    .bind(&authority_key)
                    .bind(format!("ack:{}", target_context.participant.as_str()))
                    .execute(&mut *conn)
                    .await
                    .unwrap();
                }
                "has_completion_result" => {
                    let mut conn = fixture.store.pool.acquire().await.unwrap();
                    sqlx::query(
                        "UPDATE workflow_dispatches SET completion_result = 'done' WHERE dispatch_id = 'dispatch-target'",
                    )
                    .execute(&mut *conn)
                    .await
                    .unwrap();
                }
                _ => {}
            }

            let err = commit(&fixture)
                .await
                .expect_err(&format!("case {case} must refuse commit"));
            assert!(
                matches!(err, DomainStoreErrorV1::IdentityConflict { .. }),
                "case {case} expected IdentityConflict, got {err:?}"
            );
            let mut conn = fixture.store.pool.acquire().await.unwrap();
            let target_state: String = sqlx::query_scalar(
                "SELECT state FROM workflow_dispatches WHERE dispatch_id = 'dispatch-target'",
            )
            .fetch_one(&mut *conn)
            .await
            .unwrap();
            assert_eq!(target_state, "starting", "case {case}");
        }
    }

    #[tokio::test]
    async fn fold_and_rebind_are_atomic_when_rebind_fails_mid_transaction() {
        let root = tempfile::tempdir().unwrap();
        let fixture = setup_target_started_transition(root.path()).await;
        insert_inbox_dispatch(
            &fixture.store,
            "target",
            fixture.agent_id.as_str(),
            2,
            &fixture.target_session,
            fixture.target_started_at_ms + 31,
        )
        .await;
        {
            let mut conn = fixture.store.pool.acquire().await.unwrap();
            sqlx::query(
                "CREATE TRIGGER fail_dispatch_rebind BEFORE UPDATE ON workflow_dispatch_launches \
                 BEGIN SELECT RAISE(ABORT, 'simulated crash between fold and rebind'); END",
            )
            .execute(&mut *conn)
            .await
            .unwrap();
        }

        assert!(commit(&fixture).await.is_err());

        let mut conn = fixture.store.pool.acquire().await.unwrap();
        let target_state: String = sqlx::query_scalar(
            "SELECT state FROM workflow_dispatches WHERE dispatch_id = 'dispatch-target'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(target_state, "starting", "fold must roll back with rebind");
        let source_session: String = sqlx::query_scalar(
            "SELECT session_id FROM workflow_dispatch_launches WHERE dispatch_id = 'dispatch-source'",
        )
        .fetch_one(&mut *conn)
        .await
        .unwrap();
        assert_eq!(source_session, fixture.source_session.session_id);
        let transition = fixture
            .store
            .agent_runtime_transition(&fixture.operation_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            transition.state,
            AgentRuntimeTransitionStateV1::TargetStarted
        );
    }
}
