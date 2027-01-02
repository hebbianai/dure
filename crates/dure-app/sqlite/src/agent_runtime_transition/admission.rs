use super::*;

pub(crate) async fn admit(
    pool: &SqlitePool,
    intent: &AgentRuntimeTransitionIntentV1,
    deferred: Option<AgentRuntimeDeferredTargetV1>,
    ends_at_rest: Option<&dure_app::AgentRuntimeAtRestEndV1>,
    rests_after_failure: Option<dure_app::AgentRestAfterFailureV1>,
    start_folder: Option<&str>,
) -> Result<AgentRuntimeTransitionRecordV1, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("admit_agent_runtime_transition", error))?;
    begin_immediate(&mut connection, "admit_agent_runtime_transition").await?;
    let result = async {
        let by_operation = transition_on(&mut connection, &intent.operation_id).await?;
        let by_key = transition_by_key_on(&mut connection, &intent.idempotency_key).await?;
        if by_operation.is_some() || by_key.is_some() {
            let record = replay_admission(intent, by_operation, by_key)?;
            if record.deferred_target.is_some() != deferred.is_some() {
                return Err(identity_conflict(
                    "agent runtime transition",
                    intent.operation_id.as_str(),
                    "request changed the admitted target activation policy",
                ));
            }
            return Ok(record);
        }

        require_agent_provider(&mut connection, &intent.source).await?;
        let selected = selection_on(&mut connection, &intent.source.agent_id).await?;
        if selected.as_ref() != Some(&intent.source) {
            return Err(identity_conflict(
                "agent runtime selection",
                intent.source.agent_id.as_str(),
                "the admitted source is not the active selection",
            ));
        }
        let agent = &intent.source.agent_id;
        let close = effective_close_for_agent_on(&mut connection, agent).await?;
        let active = active_transition_on(&mut connection, agent).await?;
        // Only the exact stop of a step opens it to another start. Moving the
        // Agent to another folder doesn't ask to start it.
        if let Some(step) = &active
            && !(intent.workspace_move.is_none()
                && close
                    .as_ref()
                    .is_some_and(|close| step.is_parked_by(&close.intent)))
        {
            return Err(identity_conflict(
                "agent runtime transition",
                agent.as_str(),
                format!("operation {} is already active", step.intent.operation_id),
            ));
        }
        let mut admitted = match close {
            Some(close) => {
                if deferred.is_some() {
                    return Err(identity_conflict(
                        "agent runtime transition",
                        intent.operation_id.as_str(),
                        "a closed source cannot be admitted for hibernation",
                    ));
                }
                ensure_runtime_successor_source_on(
                    &mut connection,
                    &intent.source,
                    &intent.source_authority,
                    &intent.operation_id,
                    intent.requested_at_ms,
                )
                .await?;
                // A stop removed the change a closed source kept, so this
                // mark names none. It still says what the request was: the
                // same request sent again reads as the same.
                AgentRuntimeTransitionRecordV1::after_stopped_source(
                    intent.clone(),
                    close.intent.operation_id,
                )?
                .ending_at_rest(ends_at_rest)
            }
            None => {
                AgentRuntimeTransitionRecordV1::admitted_with_activation(intent.clone(), deferred)?
                    .ending_at_rest(ends_at_rest)
                    .resting_after(rests_after_failure)
            }
        };
        // The parked step may hold, or have published, another runtime than the
        // source. This start takes that over, and the step retires with it.
        if let Some(step) = active {
            let chat = binding_for_agent_on(&mut connection, agent).await?;
            admitted = admitted.taking_over(&step, chat.as_ref())?;
            continuation::retire_step(&mut connection, &step, &intent.operation_id).await?;
        }
        require_current_runtime_authority_on(
            &mut connection,
            agent,
            admitted
                .replacement_authority
                .as_ref()
                .map_or(&intent.source_authority, |held| &held.0),
        )
        .await?;
        workspace_move::prepare(&mut connection, intent).await?;
        insert_transition(&mut connection, &admitted, start_folder).await?;
        Ok(admitted)
    }
    .await;
    finish_transaction(&mut connection, "admit_agent_runtime_transition", result).await
}

/// Commits a change of turn settings that the source's live runtime takes in
/// place: its journal record, written committed, and the selection it names,
/// in one transaction. The checks of an admission hold, except that a closing
/// source refuses it, and the same request replays its record.
pub(crate) async fn commit_in_place(
    pool: &SqlitePool,
    intent: &AgentRuntimeTransitionIntentV1,
    ends_at_rest: Option<&dure_app::AgentRuntimeAtRestEndV1>,
) -> Result<AgentRuntimeTransitionRecordV1, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("commit_agent_runtime_transition_in_place", error))?;
    begin_immediate(&mut connection, "commit_agent_runtime_transition_in_place").await?;
    let result = async {
        let by_operation = transition_on(&mut connection, &intent.operation_id).await?;
        let by_key = transition_by_key_on(&mut connection, &intent.idempotency_key).await?;
        if by_operation.is_some() || by_key.is_some() {
            let record = replay_admission(intent, by_operation, by_key)?;
            if !record.is_committed_in_place() {
                return Err(identity_conflict(
                    "agent runtime transition",
                    intent.operation_id.as_str(),
                    "the request was admitted to replace its runtime",
                ));
            }
            return Ok(record);
        }

        require_agent_provider(&mut connection, &intent.source).await?;
        let selected = selection_on(&mut connection, &intent.source.agent_id).await?;
        if selected.as_ref() != Some(&intent.source) {
            return Err(identity_conflict(
                "agent runtime selection",
                intent.source.agent_id.as_str(),
                "the admitted source is not the active selection",
            ));
        }
        require_current_runtime_authority_on(
            &mut connection,
            &intent.source.agent_id,
            &intent.source_authority,
        )
        .await?;
        if let Some(active) = active_transition_on(&mut connection, &intent.source.agent_id).await?
        {
            return Err(identity_conflict(
                "agent runtime transition",
                intent.source.agent_id.as_str(),
                format!("operation {} is already active", active.intent.operation_id),
            ));
        }
        if effective_close_for_agent_on(&mut connection, &intent.source.agent_id)
            .await?
            .is_some()
        {
            return Err(identity_conflict(
                "agent runtime transition",
                intent.operation_id.as_str(),
                "a closed source cannot change in place",
            ));
        }
        let committed = AgentRuntimeTransitionRecordV1::committed_in_place(intent.clone())?
            .ending_at_rest(ends_at_rest);
        let target = committed
            .intent
            .target_selection_at(committed.updated_at_ms)?;
        insert_transition(&mut connection, &committed, None).await?;
        update_selection(&mut connection, &intent.source, &target).await?;
        crate::agent_runtime_at_rest::settle_committed_on(&mut connection, &committed).await?;
        Ok(committed)
    }
    .await;
    finish_transaction(
        &mut connection,
        "commit_agent_runtime_transition_in_place",
        result,
    )
    .await
}
