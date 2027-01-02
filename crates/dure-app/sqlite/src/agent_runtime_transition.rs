use dure_app::{
    AgentIdV1, AgentInteractionProfileV1, AgentRuntimeBindingAuthorityV1, AgentRuntimeCloseOwnerV1,
    AgentRuntimeCloseRecordV1, AgentRuntimeDeferredTargetV1, AgentRuntimeNativeRehostCommitV1,
    AgentRuntimeSelectionV1, AgentRuntimeTransitionAdvanceRequestV1,
    AgentRuntimeTransitionAdvanceV1, AgentRuntimeTransitionEffectAuthorizationV1,
    AgentRuntimeTransitionIntentV1, AgentRuntimeTransitionRecordV1, AgentRuntimeTransitionStateV1,
    AgentRuntimeTransitionSupersedeRequestV1, DomainStoreErrorV1, OperationIdV1,
    advance_agent_runtime_transition_v1, supersede_agent_runtime_transition_v1,
    supersede_agent_runtime_transition_with_native_rehost_v1,
};
use sqlx::sqlite::SqliteRow;
use sqlx::{AssertSqlSafe, Row, SqliteConnection, SqlitePool};

use crate::SqliteDomainStore;
use crate::agent_recovery::UNFINISHED;
use crate::agent_runtime_close::{
    EFFECTIVE_CLOSE, close_owner_on, effective_close_for_agent_on,
    ensure_runtime_successor_source_on, ensure_transition_source_on, transition_follows_close_on,
};
use crate::agent_timeline::binding_for_agent_on;
use crate::checkpoint_bindings::authority_on;
use crate::error::{corrupt_row, identity_conflict, map_sqlx, serialization, storage};
use crate::schema::{begin_immediate, finish_transaction};

mod admission;
pub(crate) mod continuation;
pub(crate) mod request_replay;
mod workspace_move;
pub(crate) use admission::{admit, commit_in_place};
mod deferred;
mod idle_candidates;
pub(crate) use deferred::{authorize_wake, ensure_target_activation_on};
mod store;
pub(crate) use request_replay::resume;

/// The subfolder inside a checkout that a resumed Claude terminal transition
/// starts its target in (#2062). Frozen once at transition admission so every
/// retry sends the exact same Hmux create request.
pub(crate) const ADD_START_FOLDER: &str =
    "ALTER TABLE agent_runtime_transitions ADD COLUMN start_folder TEXT";

/// Launchers publish the initial selection after the provider started, beside
/// its binding, so it waits out a held write lock on the same schedule.
pub(crate) async fn initialize_selection(
    store: &SqliteDomainStore,
    selection: &AgentRuntimeSelectionV1,
) -> Result<AgentRuntimeSelectionV1, DomainStoreErrorV1> {
    let mut transaction = store
        .begin_immediate_with_retry("initialize_agent_runtime_selection")
        .await?;
    let result = initialize_selection_on(&mut transaction, selection).await;
    crate::session_checkout::commit_or_rollback(
        transaction,
        "initialize_agent_runtime_selection",
        result,
    )
    .await
}

pub(crate) async fn initialize_selection_on(
    connection: &mut SqliteConnection,
    selection: &AgentRuntimeSelectionV1,
) -> Result<AgentRuntimeSelectionV1, DomainStoreErrorV1> {
    selection.validate()?;
    if selection.revision != 1 || selection.selected_by_operation_id.is_some() {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "runtimeSelection",
            reason: "only an initial revision may be initialized directly".into(),
        });
    }
    require_agent_provider(connection, selection).await?;
    if let Some(existing) = selection_on(connection, &selection.agent_id).await? {
        if existing == *selection {
            return Ok(existing);
        }
        return Err(identity_conflict(
            "agent runtime selection",
            selection.agent_id.as_str(),
            "an active selection is already initialized",
        ));
    }
    if crate::agent_runtime_checkout::checkout_on(connection, &selection.agent_id)
        .await?
        .is_some_and(|record| record.admission != dure_app::SessionCheckoutAdmissionV1::Open)
    {
        return Err(storage(
            "session_checkout_closing",
            "the Agent registration is closing",
        ));
    }
    insert_selection(connection, selection).await?;
    Ok(selection.clone())
}

pub(crate) async fn selection(
    pool: &SqlitePool,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentRuntimeSelectionV1>, DomainStoreErrorV1> {
    let row = sqlx::query(
        r#"
        SELECT
            agent_id,
            schema_version,
            provider_id,
            interaction_profile,
            revision,
            selected_by_operation_id,
            selection_json,
            updated_at_ms
        FROM agent_runtime_selections
        WHERE agent_id = ?1
        "#,
    )
    .bind(agent_id.as_str())
    .fetch_optional(pool)
    .await
    .map_err(|error| map_sqlx("read_agent_runtime_selection", error))?;
    row.map(selection_from_row).transpose()
}

pub(crate) async fn startup_recovery_candidates(
    pool: &SqlitePool,
) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
    query_recovery_candidates(pool, true).await
}

pub(crate) async fn incomplete_recovery_candidates(
    pool: &SqlitePool,
) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
    query_recovery_candidates(pool, false).await
}

// Use the partial index's predicate on both reads. Without it the deferred
// check scans the entire transition journal once per structured Agent.
fn recovery_candidates_sql() -> String {
    format!(
        r#"
        SELECT agent_id FROM (
            SELECT agent_id
            FROM agent_runtime_closes
            WHERE state = 'admitted'
               OR (state = 'stopped' AND removal_json IS NOT NULL
                   AND json_extract(removal_json, '$.completedAtMs') IS NULL)
            UNION
            SELECT agent_id
            FROM agent_runtime_transitions
            WHERE {ACTIVE_TRANSITION}
              AND (state IN ('admitted', 'target_started')
                OR (state = 'source_stopped'
                    AND COALESCE(json_extract(record_json, '$.deferredTarget.state'), '') != 'waiting'))
            UNION
            SELECT agent_id FROM agent_runtime_selections AS selections
            WHERE ?1 AND interaction_profile = 'structured_protocol'
              AND NOT EXISTS (
                  SELECT 1 FROM agent_runtime_transitions AS transition
                  WHERE transition.agent_id = selections.agent_id
                    AND transition.{ACTIVE_TRANSITION}
                    AND transition.state = 'source_stopped'
                    AND json_extract(transition.record_json, '$.deferredTarget.state') = 'waiting'
              )
              AND NOT EXISTS (
                  SELECT 1 FROM agent_runtime_closes AS closes
                  WHERE {EFFECTIVE_CLOSE} AND closes.state = 'stopped'
              )
            UNION
            SELECT agent.agent_id FROM agents AS agent
            JOIN session_checkout_bindings AS checkout ON checkout.owner_id = agent.checkout_owner_id
            WHERE checkout.admission = 'closing'
              AND NOT EXISTS (SELECT 1 FROM agent_runtime_selections AS selected
                              WHERE selected.agent_id = agent.agent_id)
        )
        ORDER BY agent_id
        "#
    )
}

async fn query_recovery_candidates(
    pool: &SqlitePool,
    include_stable_structured: bool,
) -> Result<Vec<AgentIdV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(AssertSqlSafe(recovery_candidates_sql()))
        .bind(include_stable_structured)
        .fetch_all(pool)
        .await
        .map_err(|error| map_sqlx("read_agent_runtime_recovery_candidates", error))?;
    rows.into_iter()
        .map(|row| {
            let agent_id: String = row
                .try_get("agent_id")
                .map_err(|error| corrupt_row("agent_runtime_recovery_candidates", error))?;
            AgentIdV1::new(agent_id).map_err(|error| {
                storage(
                    "corrupt_agent_runtime_recovery_candidate",
                    error.to_string(),
                )
            })
        })
        .collect()
}

pub(crate) async fn advance(
    pool: &SqlitePool,
    request: &AgentRuntimeTransitionAdvanceRequestV1,
) -> Result<AgentRuntimeTransitionRecordV1, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("advance_agent_runtime_transition", error))?;
    begin_immediate(&mut connection, "advance_agent_runtime_transition").await?;
    let result = advance_on(&mut connection, request).await;
    finish_transaction(&mut connection, "advance_agent_runtime_transition", result).await
}

pub(crate) async fn advance_on(
    connection: &mut SqliteConnection,
    request: &AgentRuntimeTransitionAdvanceRequestV1,
) -> Result<AgentRuntimeTransitionRecordV1, DomainStoreErrorV1> {
    request.validate()?;
    let current = transition_on(connection, &request.operation_id)
        .await?
        .ok_or_else(|| DomainStoreErrorV1::NotFound {
            entity: "agent runtime transition",
            id: request.operation_id.as_str().into(),
        })?;
    let next = advance_agent_runtime_transition_v1(&current, request)?;
    if let AgentRuntimeTransitionAdvanceV1::TargetStarted { authority, .. } = &request.advance {
        require_current_runtime_authority_on(
            connection,
            &current.intent.source.agent_id,
            authority,
        )
        .await?;
    }
    if next == current {
        if current.state == AgentRuntimeTransitionStateV1::Committed {
            require_committed_selection(connection, &current).await?;
            let authority = current.target_authority.as_ref().ok_or_else(|| {
                storage(
                    "corrupt_agent_runtime_transition_commit",
                    "committed transition has no target authority",
                )
            })?;
            require_current_runtime_generation_authority_on(
                connection,
                &current.intent.source.agent_id,
                authority,
            )
            .await?;
        }
        return Ok(current);
    }

    if next.state == AgentRuntimeTransitionStateV1::Committed {
        let selected = selection_on(connection, &current.intent.source.agent_id).await?;
        if selected.as_ref() != Some(&current.intent.source) {
            return Err(identity_conflict(
                "agent runtime selection",
                current.intent.source.agent_id.as_str(),
                "the source selection changed before transition commit",
            ));
        }
        let target = next.intent.target_selection_at(next.updated_at_ms)?;
        let authority = next.target_authority.as_ref().ok_or_else(|| {
            storage(
                "corrupt_agent_runtime_transition_commit",
                "committed transition has no target authority",
            )
        })?;
        require_current_runtime_generation_authority_on(
            connection,
            &current.intent.source.agent_id,
            authority,
        )
        .await?;
        workspace_move::commit(connection, &next).await?;
        update_selection(connection, &current.intent.source, &target).await?;
        crate::agent_runtime_dispatch::rebind_committed_transition_on(connection, &next).await?;
        crate::agent_runtime_at_rest::settle_committed_on(connection, &next).await?;
        crate::agent_queue::context::runtime_replaced_on(
            connection,
            &target.agent_id,
            Some(&next.intent.idempotency_key),
            &next.intent.source_authority,
            next.intent.provider_conversation_ref.as_option(),
            match authority {
                AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
                    Some(&authority.binding.session_id)
                }
                AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. } => None,
            },
        )
        .await?;
    }
    if next.state == AgentRuntimeTransitionStateV1::SourceRetained {
        // The selection stays, so no `update_selection` settles the input the
        // conversation accepted for the target.
        crate::agent_queue::settle_for_selection_on(
            connection,
            &next.intent.source,
            next.updated_at_ms,
        )
        .await?;
    }
    update_transition(connection, &current, &next).await?;
    if current.deferred_target == Some(AgentRuntimeDeferredTargetV1::WakeAfterStop)
        && next.state == AgentRuntimeTransitionStateV1::SourceStopped
    {
        return grant_wake_after_stop(connection, next).await;
    }
    Ok(next)
}

/// Every caller that records the stop of a hibernation admitted to wake
/// after it gets the wake granted in the same transaction, through the one
/// owner of wakes, a revision after the stop. A wake refused there leaves
/// the stop recorded and the runtime asleep, where a person can still wake
/// it; only a failed write undoes both.
async fn grant_wake_after_stop(
    connection: &mut SqliteConnection,
    stopped: AgentRuntimeTransitionRecordV1,
) -> Result<AgentRuntimeTransitionRecordV1, DomainStoreErrorV1> {
    let granted = match stopped.wake_after_stop(stopped.updated_at_ms) {
        Ok(request) => deferred::authorize_wake_on(connection, &stopped, &request, false).await,
        Err(error) => Err(error),
    };
    match granted {
        Ok(
            AgentRuntimeTransitionEffectAuthorizationV1::Authorized(woken)
            | AgentRuntimeTransitionEffectAuthorizationV1::Replayed(woken),
        ) => Ok(woken),
        Err(
            DomainStoreErrorV1::InvalidRecord { .. }
            | DomainStoreErrorV1::IdentityConflict { .. }
            | DomainStoreErrorV1::RevisionConflict { .. }
            | DomainStoreErrorV1::NotFound { .. },
        ) => Ok(stopped),
        Err(error) => Err(error),
    }
}

pub(crate) async fn require_current_runtime_authority_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    authority: &AgentRuntimeBindingAuthorityV1,
) -> Result<(), DomainStoreErrorV1> {
    match authority {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding } => {
            if binding_for_agent_on(connection, agent_id).await?.as_ref() != Some(binding) {
                return Err(identity_conflict(
                    "agent interaction binding",
                    agent_id.as_str(),
                    "the runtime transition authority is not the active binding",
                ));
            }
        }
        AgentRuntimeBindingAuthorityV1::NativeCli { authority } => {
            if authority_on(connection, agent_id).await?.as_ref() != Some(authority) {
                return Err(identity_conflict(
                    "agent checkpoint binding authority",
                    agent_id.as_str(),
                    "the runtime transition authority is not the active binding",
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn runtime_generation_authority_converges_from(
    expected: &AgentRuntimeBindingAuthorityV1,
    current: &AgentRuntimeBindingAuthorityV1,
) -> bool {
    match (expected, current) {
        (
            AgentRuntimeBindingAuthorityV1::NativeCli {
                authority: expected,
            },
            AgentRuntimeBindingAuthorityV1::NativeCli { authority: current },
        ) => {
            expected.schema_version == current.schema_version
                && expected.binding.agent_id == current.binding.agent_id
                && expected.binding.runtime_kind_id == current.binding.runtime_kind_id
                && expected.binding.session_id == current.binding.session_id
                && expected.binding.credential_reference_id
                    == current.binding.credential_reference_id
                && expected.binding.binding_generation == current.binding.binding_generation
                && expected.binding.bound_at_ms == current.binding.bound_at_ms
                && (expected.binding.provider_conversation_id
                    == current.binding.provider_conversation_id
                    || (expected.binding.provider_conversation_id.is_none()
                        && current.binding.provider_conversation_id.is_some()))
                && expected.runtime_workspace_id == current.runtime_workspace_id
                && expected.runner_principal == current.runner_principal
                && expected.runner_instance == current.runner_instance
                && expected.channel_epoch == current.channel_epoch
                && expected.host_instance_id == current.host_instance_id
                && expected.terminal_epoch == current.terminal_epoch
                && expected.updated_at_ms == current.updated_at_ms
        }
        (
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: left },
            AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding: right },
        ) => left == right,
        _ => false,
    }
}

async fn require_current_runtime_generation_authority_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    expected: &AgentRuntimeBindingAuthorityV1,
) -> Result<(), DomainStoreErrorV1> {
    let current = match expected {
        AgentRuntimeBindingAuthorityV1::StructuredProtocol { .. } => {
            binding_for_agent_on(connection, agent_id)
                .await?
                .map(|binding| AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding })
        }
        AgentRuntimeBindingAuthorityV1::NativeCli { .. } => authority_on(connection, agent_id)
            .await?
            .map(|authority| AgentRuntimeBindingAuthorityV1::NativeCli { authority }),
    };
    if current
        .as_ref()
        .is_none_or(|current| !runtime_generation_authority_converges_from(expected, current))
    {
        return Err(identity_conflict(
            "agent runtime authority",
            agent_id.as_str(),
            "the runtime transition target is no longer the current generation",
        ));
    }
    Ok(())
}

pub(crate) async fn supersede(
    pool: &SqlitePool,
    request: &AgentRuntimeTransitionSupersedeRequestV1,
    ends_at_rest: Option<&dure_app::AgentRuntimeAtRestEndV1>,
    start_folder: Option<&str>,
) -> Result<AgentRuntimeTransitionEffectAuthorizationV1, DomainStoreErrorV1> {
    request.validate()?;
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("supersede_agent_runtime_transition", error))?;
    begin_immediate(&mut connection, "supersede_agent_runtime_transition").await?;
    let result = async {
        let current = transition_on(&mut connection, &request.operation_id)
            .await?
            .ok_or_else(|| DomainStoreErrorV1::NotFound {
                entity: "agent runtime transition",
                id: request.operation_id.as_str().into(),
            })?;
        ensure_transition_source_on(&mut connection, &current).await?;
        if current.state == AgentRuntimeTransitionStateV1::Superseded {
            return replay_supersede(&mut connection, &current, request).await;
        }
        let (superseded, successor) = supersede_agent_runtime_transition_v1(&current, request)?;
        // A person's newer change ends the change their Agent keeps now, not
        // the one the transition it replaces named (#3902).
        let successor = match ends_at_rest {
            Some(end) => successor.ending_at_rest(Some(end)),
            None => successor,
        };
        // A target in another folder is known by the failed transition alone.
        let successor = if current.intent.workspace_move.is_none()
            && let Some(chat) = crate::agent_timeline::binding_for_agent_on(
                &mut connection,
                &current.intent.source.agent_id,
            )
            .await?
        {
            successor.replacing_current_chat(&chat)
        } else {
            successor
        };
        let selected = selection_on(&mut connection, &current.intent.source.agent_id).await?;
        if selected.as_ref() != Some(&current.intent.source) {
            return Err(identity_conflict(
                "agent runtime selection",
                current.intent.source.agent_id.as_str(),
                "the source selection changed before supersede",
            ));
        }
        if current.state == AgentRuntimeTransitionStateV1::Admitted {
            require_agent_provider(&mut connection, &current.intent.source).await?;
            require_current_runtime_authority_on(
                &mut connection,
                &current.intent.source.agent_id,
                &current.intent.source_authority,
            )
            .await?;
        }
        if transition_on(&mut connection, &successor.intent.operation_id)
            .await?
            .is_some()
            || transition_by_key_on(&mut connection, &successor.intent.idempotency_key)
                .await?
                .is_some()
        {
            return Err(DomainStoreErrorV1::IdempotencyConflict {
                reason: "runtime transition successor identity is already used".into(),
            });
        }
        update_transition(&mut connection, &current, &superseded).await?;
        insert_transition(&mut connection, &successor, start_folder).await?;
        Ok(AgentRuntimeTransitionEffectAuthorizationV1::Authorized(
            successor,
        ))
    }
    .await;
    finish_transaction(
        &mut connection,
        "supersede_agent_runtime_transition",
        result,
    )
    .await
}

async fn replay_supersede(
    connection: &mut SqliteConnection,
    current: &AgentRuntimeTransitionRecordV1,
    request: &AgentRuntimeTransitionSupersedeRequestV1,
) -> Result<AgentRuntimeTransitionEffectAuthorizationV1, DomainStoreErrorV1> {
    if request
        .expected_journal_revision
        .checked_add(1)
        .is_none_or(|revision| revision != current.journal_revision)
    {
        return Err(DomainStoreErrorV1::RevisionConflict {
            agent_id: current.intent.source.agent_id.as_str().into(),
            expected_revision: request.expected_journal_revision,
            actual_revision: Some(current.journal_revision),
        });
    }
    if current.superseded_by_operation_id.as_ref() != Some(&request.successor_intent.operation_id) {
        return Err(DomainStoreErrorV1::IdempotencyConflict {
            reason: "runtime transition was superseded by a different operation".into(),
        });
    }
    let successor = transition_on(connection, &request.successor_intent.operation_id)
        .await?
        .ok_or_else(|| {
            storage(
                "corrupt_agent_runtime_transition_supersede",
                "superseded transition has no successor",
            )
        })?;
    if successor.intent != request.successor_intent {
        return Err(DomainStoreErrorV1::IdempotencyConflict {
            reason: "runtime transition successor has a different intent".into(),
        });
    }
    Ok(AgentRuntimeTransitionEffectAuthorizationV1::Replayed(
        successor,
    ))
}

pub(crate) async fn transition(
    pool: &SqlitePool,
    operation_id: &OperationIdV1,
) -> Result<Option<AgentRuntimeTransitionRecordV1>, DomainStoreErrorV1> {
    let row = transition_row_by_operation(pool, operation_id).await?;
    row.map(transition_from_row).transpose()
}

pub(crate) async fn transition_by_idempotency_key(
    pool: &SqlitePool,
    idempotency_key: &str,
) -> Result<Option<AgentRuntimeTransitionRecordV1>, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("read_agent_runtime_transition", error))?;
    transition_by_key_on(&mut connection, idempotency_key).await
}

pub(crate) async fn active_transition(
    pool: &SqlitePool,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentRuntimeTransitionRecordV1>, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("read_active_agent_runtime_transition", error))?;
    active_transition_on(&mut connection, agent_id).await
}

pub(crate) async fn discard_admitted(
    pool: &SqlitePool,
    operation_id: &OperationIdV1,
    expected_journal_revision: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("discard_admitted_agent_runtime_transition", error))?;
    begin_immediate(&mut connection, "discard_admitted_agent_runtime_transition").await?;
    let result = async {
        let deleted = sqlx::query(AssertSqlSafe(format!(
            "DELETE FROM agent_runtime_transitions \
             WHERE operation_id = ?1 AND state = 'admitted' AND journal_revision = ?2 \
               AND NOT EXISTS ( \
                   SELECT 1 FROM agent_runtime_transition_requests AS req \
                   WHERE req.agent_id = agent_runtime_transitions.agent_id \
                     AND json_extract(req.outcome_json, '$.operationId') = agent_runtime_transitions.operation_id \
               ) \
               AND NOT EXISTS ( \
                   SELECT 1 FROM agent_recoveries AS r \
                   WHERE r.agent_id = agent_runtime_transitions.agent_id \
                     AND {UNFINISHED} \
               )"
        )))
        .bind(operation_id.as_str())
        .bind(expected_journal_revision)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("discard_admitted_agent_runtime_transition", error))?;
        Ok(deleted.rows_affected() == 1)
    }
    .await;
    finish_transaction(
        &mut connection,
        "discard_admitted_agent_runtime_transition",
        result,
    )
    .await
}

async fn require_agent_provider(
    connection: &mut SqliteConnection,
    selection: &AgentRuntimeSelectionV1,
) -> Result<(), DomainStoreErrorV1> {
    let provider: Option<String> =
        sqlx::query_scalar("SELECT provider_id FROM agents WHERE agent_id = ?1")
            .bind(selection.agent_id.as_str())
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_agent_runtime_selection_agent", error))?;
    match provider {
        None => Err(DomainStoreErrorV1::NotFound {
            entity: "agent",
            id: selection.agent_id.as_str().into(),
        }),
        Some(provider) if provider != selection.provider_id.as_str() => Err(identity_conflict(
            "agent runtime selection",
            selection.agent_id.as_str(),
            "providerId differs from the durable Agent",
        )),
        Some(_) => Ok(()),
    }
}

async fn insert_selection(
    connection: &mut SqliteConnection,
    selection: &AgentRuntimeSelectionV1,
) -> Result<(), DomainStoreErrorV1> {
    let selection_json = serde_json::to_string(selection)
        .map_err(|error| serialization("agent runtime selection", error))?;
    sqlx::query(
        r#"
        INSERT INTO agent_runtime_selections (
            agent_id,
            schema_version,
            provider_id,
            interaction_profile,
            revision,
            selected_by_operation_id,
            selection_json,
            updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
        "#,
    )
    .bind(selection.agent_id.as_str())
    .bind(i64::from(selection.schema_version))
    .bind(selection.provider_id.as_str())
    .bind(profile_name(selection.interaction_profile))
    .bind(selection.revision)
    .bind(
        selection
            .selected_by_operation_id
            .as_ref()
            .map(OperationIdV1::as_str),
    )
    .bind(selection_json)
    .bind(selection.updated_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("initialize_agent_runtime_selection", error))?;
    Ok(())
}

/// Replaces the Agent's selection with `target` and settles what the change
/// leaves behind in the Agent's conversation queue and active goal. Every
/// commit of a new runtime selection goes through here.
pub(crate) async fn update_selection(
    connection: &mut SqliteConnection,
    source: &AgentRuntimeSelectionV1,
    target: &AgentRuntimeSelectionV1,
) -> Result<(), DomainStoreErrorV1> {
    let selection_json = serde_json::to_string(target)
        .map_err(|error| serialization("agent runtime selection", error))?;
    let result = sqlx::query(
        r#"
        UPDATE agent_runtime_selections SET
            schema_version = ?2,
            provider_id = ?3,
            interaction_profile = ?4,
            revision = ?5,
            selected_by_operation_id = ?6,
            selection_json = ?7,
            updated_at_ms = ?8
        WHERE agent_id = ?1 AND revision = ?9
        "#,
    )
    .bind(target.agent_id.as_str())
    .bind(i64::from(target.schema_version))
    .bind(target.provider_id.as_str())
    .bind(profile_name(target.interaction_profile))
    .bind(target.revision)
    .bind(
        target
            .selected_by_operation_id
            .as_ref()
            .map(OperationIdV1::as_str),
    )
    .bind(selection_json)
    .bind(target.updated_at_ms)
    .bind(source.revision)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("commit_agent_runtime_selection", error))?;
    if result.rows_affected() != 1 {
        return Err(identity_conflict(
            "agent runtime selection",
            source.agent_id.as_str(),
            "selection revision changed before commit",
        ));
    }
    if target.provider_id != source.provider_id {
        move_agent_provider_on(connection, source, target).await?;
    }
    crate::agent_queue::settle_for_selection_on(connection, target, target.updated_at_ms).await?;
    crate::agent_goals::settle_for_selection_on(connection, target, target.updated_at_ms).await?;
    Ok(())
}

/// The durable Agent goes on with the provider its new selection runs
/// (#2857), in the commit that selects it.
async fn move_agent_provider_on(
    connection: &mut SqliteConnection,
    source: &AgentRuntimeSelectionV1,
    target: &AgentRuntimeSelectionV1,
) -> Result<(), DomainStoreErrorV1> {
    let moved = sqlx::query(
        r#"
        UPDATE agents SET provider_id = ?2, updated_at_ms = MAX(updated_at_ms, ?4)
        WHERE agent_id = ?1 AND provider_id = ?3
        "#,
    )
    .bind(target.agent_id.as_str())
    .bind(target.provider_id.as_str())
    .bind(source.provider_id.as_str())
    .bind(target.updated_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("commit_agent_provider", error))?;
    if moved.rows_affected() != 1 {
        return Err(identity_conflict(
            "agent runtime selection",
            source.agent_id.as_str(),
            "the durable Agent no longer runs the source's provider",
        ));
    }
    Ok(())
}

pub(crate) async fn selection_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentRuntimeSelectionV1>, DomainStoreErrorV1> {
    let row = sqlx::query(AssertSqlSafe(format!(
        "SELECT {SELECTION_COLUMNS} FROM agent_runtime_selections AS selections \
         WHERE selections.agent_id = ?1"
    )))
    .bind(agent_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_runtime_selection", error))?;
    row.map(selection_from_row).transpose()
}

/// What `selection_from_row` reads, of the row `selections`.
pub(crate) const SELECTION_COLUMNS: &str = "selections.agent_id, selections.schema_version, \
    selections.provider_id, selections.interaction_profile, selections.revision, \
    selections.selected_by_operation_id, selections.selection_json, selections.updated_at_ms";

/// A runtime change that has not settled. One Agent has at most one.
pub(crate) const ACTIVE_TRANSITION: &str =
    "state NOT IN ('committed', 'source_retained', 'superseded')";

pub(crate) fn selection_from_row(
    row: SqliteRow,
) -> Result<AgentRuntimeSelectionV1, DomainStoreErrorV1> {
    let selection_json: String = row
        .try_get("selection_json")
        .map_err(|error| corrupt_row("agent_runtime_selections", error))?;
    let selection: AgentRuntimeSelectionV1 = serde_json::from_str(&selection_json)
        .map_err(|error| serialization("agent runtime selection", error))?;
    selection.validate()?;
    let stored = (
        row.try_get::<String, _>("agent_id")
            .map_err(|error| corrupt_row("agent_runtime_selections", error))?,
        row.try_get::<i64, _>("schema_version")
            .map_err(|error| corrupt_row("agent_runtime_selections", error))?,
        row.try_get::<String, _>("provider_id")
            .map_err(|error| corrupt_row("agent_runtime_selections", error))?,
        row.try_get::<String, _>("interaction_profile")
            .map_err(|error| corrupt_row("agent_runtime_selections", error))?,
        row.try_get::<i64, _>("revision")
            .map_err(|error| corrupt_row("agent_runtime_selections", error))?,
        row.try_get::<Option<String>, _>("selected_by_operation_id")
            .map_err(|error| corrupt_row("agent_runtime_selections", error))?,
        row.try_get::<i64, _>("updated_at_ms")
            .map_err(|error| corrupt_row("agent_runtime_selections", error))?,
    );
    let projected = (
        selection.agent_id.as_str().to_owned(),
        i64::from(selection.schema_version),
        selection.provider_id.as_str().to_owned(),
        profile_name(selection.interaction_profile).to_owned(),
        selection.revision,
        selection
            .selected_by_operation_id
            .as_ref()
            .map(|operation| operation.as_str().to_owned()),
        selection.updated_at_ms,
    );
    if stored != projected {
        return Err(storage(
            "corrupt_agent_runtime_selection",
            "selection columns do not match selection_json",
        ));
    }
    Ok(selection)
}

fn replay_admission(
    intent: &AgentRuntimeTransitionIntentV1,
    by_operation: Option<AgentRuntimeTransitionRecordV1>,
    by_key: Option<AgentRuntimeTransitionRecordV1>,
) -> Result<AgentRuntimeTransitionRecordV1, DomainStoreErrorV1> {
    match (by_operation, by_key) {
        (Some(operation), Some(key))
            if operation.intent.operation_id == key.intent.operation_id
                && operation.intent == *intent =>
        {
            Ok(operation)
        }
        (Some(operation), None) if operation.intent == *intent => Ok(operation),
        (None, Some(key)) if key.intent == *intent => Ok(key),
        _ => Err(DomainStoreErrorV1::IdempotencyConflict {
            reason: format!(
                "runtime transition operation {} or key {:?} has a different intent",
                intent.operation_id, intent.idempotency_key
            ),
        }),
    }
}

async fn insert_transition(
    connection: &mut SqliteConnection,
    record: &AgentRuntimeTransitionRecordV1,
    start_folder: Option<&str>,
) -> Result<(), DomainStoreErrorV1> {
    let record_json = serde_json::to_string(record)
        .map_err(|error| serialization("agent runtime transition", error))?;
    let start_folder = start_folder.filter(|folder| !folder.is_empty());
    sqlx::query(
        r#"
        INSERT INTO agent_runtime_transitions (
            operation_id,
            idempotency_key,
            agent_id,
            state,
            journal_revision,
            record_json,
            created_at_ms,
            updated_at_ms,
            start_folder
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        "#,
    )
    .bind(record.intent.operation_id.as_str())
    .bind(&record.intent.idempotency_key)
    .bind(record.intent.source.agent_id.as_str())
    .bind(record.state.as_str())
    .bind(record.journal_revision)
    .bind(record_json)
    .bind(record.created_at_ms)
    .bind(record.updated_at_ms)
    .bind(start_folder)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("admit_agent_runtime_transition", error))?;
    Ok(())
}

/// The subfolder inside a checkout recorded at admission for transition
/// `operation_id`, or `None` when the target starts at its workspace root or
/// predates this field.
pub(crate) async fn start_folder(
    pool: &SqlitePool,
    operation_id: &OperationIdV1,
) -> Result<Option<String>, DomainStoreErrorV1> {
    let folder: Option<String> = sqlx::query_scalar(
        "SELECT start_folder FROM agent_runtime_transitions WHERE operation_id = ?1",
    )
    .bind(operation_id.as_str())
    .fetch_optional(pool)
    .await
    .map_err(|error| map_sqlx("read_agent_runtime_transition_start_folder", error))?
    .flatten();
    Ok(folder.filter(|folder| !folder.is_empty()))
}

pub(crate) async fn supersede_for_native_rehost_on(
    connection: &mut SqliteConnection,
    current: &AgentRuntimeTransitionRecordV1,
    request: &AgentRuntimeNativeRehostCommitV1,
) -> Result<AgentRuntimeTransitionRecordV1, DomainStoreErrorV1> {
    let superseded = supersede_agent_runtime_transition_with_native_rehost_v1(current, request)?;
    update_transition(connection, current, &superseded).await?;
    Ok(superseded)
}

async fn update_transition(
    connection: &mut SqliteConnection,
    current: &AgentRuntimeTransitionRecordV1,
    next: &AgentRuntimeTransitionRecordV1,
) -> Result<(), DomainStoreErrorV1> {
    let record_json = serde_json::to_string(next)
        .map_err(|error| serialization("agent runtime transition", error))?;
    let result = sqlx::query(
        r#"
        UPDATE agent_runtime_transitions SET
            state = ?2,
            journal_revision = ?3,
            record_json = ?4,
            updated_at_ms = ?5
        WHERE operation_id = ?1 AND journal_revision = ?6
        "#,
    )
    .bind(next.intent.operation_id.as_str())
    .bind(next.state.as_str())
    .bind(next.journal_revision)
    .bind(record_json)
    .bind(next.updated_at_ms)
    .bind(current.journal_revision)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("advance_agent_runtime_transition", error))?;
    if result.rows_affected() != 1 {
        return Err(DomainStoreErrorV1::RevisionConflict {
            agent_id: current.intent.source.agent_id.as_str().into(),
            expected_revision: current.journal_revision,
            actual_revision: None,
        });
    }
    Ok(())
}

async fn require_committed_selection(
    connection: &mut SqliteConnection,
    record: &AgentRuntimeTransitionRecordV1,
) -> Result<(), DomainStoreErrorV1> {
    let target = record.intent.target_selection_at(record.updated_at_ms)?;
    let selected = selection_on(connection, &target.agent_id).await?;
    if selected.as_ref() != Some(&target) {
        return Err(storage(
            "corrupt_agent_runtime_transition_commit",
            "committed transition is not the active runtime selection",
        ));
    }
    Ok(())
}

pub(crate) async fn transition_on(
    connection: &mut SqliteConnection,
    operation_id: &OperationIdV1,
) -> Result<Option<AgentRuntimeTransitionRecordV1>, DomainStoreErrorV1> {
    let row = sqlx::query(
        r#"
        SELECT
            operation_id,
            idempotency_key,
            agent_id,
            state,
            journal_revision,
            record_json,
            created_at_ms,
            updated_at_ms
        FROM agent_runtime_transitions
        WHERE operation_id = ?1
        "#,
    )
    .bind(operation_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_runtime_transition", error))?;
    row.map(transition_from_row).transpose()
}

/// The selection `selection` was reached from by changes of turn settings
/// alone: back from it, each revision above `floor` that a change committed
/// in place selected (#2718). Such a change keeps the runtime, its account
/// and its conversation, so what held the earlier selection holds this one.
/// Any other change, or a revision at `floor`, ends the walk. Each step goes
/// one revision back, so it ends.
pub(crate) async fn selection_before_in_place_on(
    connection: &mut SqliteConnection,
    mut selection: AgentRuntimeSelectionV1,
    floor: i64,
) -> Result<AgentRuntimeSelectionV1, DomainStoreErrorV1> {
    while selection.revision > floor
        && let Some(operation_id) = &selection.selected_by_operation_id
        && let Some(transition) = transition_on(connection, operation_id).await?
        && transition.is_committed_in_place()
        && transition
            .intent
            .target_selection_at(transition.updated_at_ms)
            .is_ok_and(|target| target == selection)
    {
        selection = transition.intent.source;
    }
    Ok(selection)
}

impl SqliteDomainStore {
    /// [`selection_before_in_place_on`], read on its own.
    pub async fn agent_runtime_selection_before_in_place(
        &self,
        selection: &AgentRuntimeSelectionV1,
        floor: i64,
    ) -> Result<AgentRuntimeSelectionV1, DomainStoreErrorV1> {
        if selection.revision <= floor {
            return Ok(selection.clone());
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_agent_runtime_selection", error))?;
        selection_before_in_place_on(&mut connection, selection.clone(), floor).await
    }

    /// Every open Agent in `project_id` together with its current runtime
    /// selection, ordered by agent ID. Used by `project_accounts.get` to
    /// report agents currently running outside a project's account set without
    /// stopping or moving them.
    pub async fn open_project_agent_selections(
        &self,
        project_id: &dure_app::ProjectIdV1,
    ) -> Result<Vec<(String, AgentRuntimeSelectionV1)>, DomainStoreErrorV1> {
        let statement = AssertSqlSafe(format!(
            "SELECT agents.display_name, {SELECTION_COLUMNS} \
             FROM agents \
             JOIN workspaces ON workspaces.workspace_id = agents.workspace_id \
             JOIN agent_runtime_selections AS selections ON selections.agent_id = agents.agent_id \
             WHERE workspaces.project_id = ?1 \
             AND NOT EXISTS (SELECT 1 FROM agent_runtime_closes AS closes WHERE {EFFECTIVE_CLOSE}) \
             ORDER BY agents.agent_id"
        ));
        let rows = sqlx::query(statement)
            .bind(project_id.as_str())
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_open_project_agent_selections", error))?;
        let mut results = Vec::with_capacity(rows.len());
        for row in rows {
            let display_name: String = row.get("display_name");
            let selection = selection_from_row(row)?;
            results.push((display_name, selection));
        }
        Ok(results)
    }
}

async fn transition_by_key_on(
    connection: &mut SqliteConnection,
    idempotency_key: &str,
) -> Result<Option<AgentRuntimeTransitionRecordV1>, DomainStoreErrorV1> {
    let row = sqlx::query(
        r#"
        SELECT
            operation_id,
            idempotency_key,
            agent_id,
            state,
            journal_revision,
            record_json,
            created_at_ms,
            updated_at_ms
        FROM agent_runtime_transitions
        WHERE idempotency_key = ?1
        "#,
    )
    .bind(idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_runtime_transition", error))?;
    if let Some(row) = row {
        return transition_from_row(row).map(Some);
    }
    request_replay::by_key(connection, idempotency_key).await
}

pub(crate) async fn active_transition_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<Option<AgentRuntimeTransitionRecordV1>, DomainStoreErrorV1> {
    let row = sqlx::query(AssertSqlSafe(format!(
        r#"
        SELECT
            operation_id,
            idempotency_key,
            agent_id,
            state,
            journal_revision,
            record_json,
            created_at_ms,
            updated_at_ms
        FROM agent_runtime_transitions
        WHERE agent_id = ?1 AND {ACTIVE_TRANSITION}
        "#,
    )))
    .bind(agent_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_active_agent_runtime_transition", error))?;
    row.map(transition_from_row).transpose()
}

/// Whether an active native runtime transition (in `source_stopped` or
/// `target_started`, and not deferred) is currently publishing `session` as
/// its target Session. A started target still counts: only the commit rebinds
/// the source's Dispatch to it.
pub(crate) async fn has_pending_native_transition_for_session(
    pool: &SqlitePool,
    session: &dure_app::WorkflowSessionGenerationV1,
) -> Result<bool, DomainStoreErrorV1> {
    session.validate()?;
    let rows = sqlx::query(
        r#"
        SELECT
            operation_id,
            idempotency_key,
            agent_id,
            state,
            journal_revision,
            record_json,
            created_at_ms,
            updated_at_ms
        FROM agent_runtime_transitions
        WHERE state IN ('source_stopped', 'target_started')
        "#,
    )
    .fetch_all(pool)
    .await
    .map_err(|error| map_sqlx("read_pending_native_transitions_for_session", error))?;
    for row in rows {
        let record = transition_from_row(row)?;
        if pending_native_transition_targets_session(&record, session) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn pending_native_transition_targets_session(
    record: &AgentRuntimeTransitionRecordV1,
    session: &dure_app::WorkflowSessionGenerationV1,
) -> bool {
    if record.intent.target_interaction_profile != AgentInteractionProfileV1::NativeCli
        || record.target_is_deferred()
    {
        return false;
    }
    let target_provider = record.intent.target_provider_id().as_str();
    let provider_matches = target_provider == session.provider_id.as_str()
        || target_provider.strip_prefix("provider.") == Some(session.provider_id.as_str());
    if !provider_matches {
        return false;
    }
    if let Some(AgentRuntimeBindingAuthorityV1::NativeCli { authority }) =
        record.target_authority.as_ref()
    {
        return authority.binding.session_id == session.session_id
            && authority.runtime_workspace_id == session.workspace_id
            && authority.runner_principal == session.runner_principal
            && authority.runner_instance == session.runner_instance
            && authority.channel_epoch == session.channel_epoch
            && authority.host_instance_id == session.host_instance_id
            && authority.terminal_epoch == session.terminal_epoch;
    }
    if record.state != AgentRuntimeTransitionStateV1::SourceStopped {
        return false;
    }
    if record
        .intent
        .workspace_move
        .as_ref()
        .is_some_and(|movement| {
            movement.target_workspace.workspace_id.as_str() != session.workspace_id
        })
    {
        return false;
    }
    let attempt_operation_id = record
        .last_repair_operation_id
        .as_ref()
        .unwrap_or(&record.intent.operation_id);
    dure_app::agent_runtime_native_launch_identity_v1(attempt_operation_id).session_id
        == session.session_id
}

async fn transition_row_by_operation(
    pool: &SqlitePool,
    operation_id: &OperationIdV1,
) -> Result<Option<SqliteRow>, DomainStoreErrorV1> {
    sqlx::query(
        r#"
        SELECT
            operation_id,
            idempotency_key,
            agent_id,
            state,
            journal_revision,
            record_json,
            created_at_ms,
            updated_at_ms
        FROM agent_runtime_transitions
        WHERE operation_id = ?1
        "#,
    )
    .bind(operation_id.as_str())
    .fetch_optional(pool)
    .await
    .map_err(|error| map_sqlx("read_agent_runtime_transition", error))
}

fn transition_from_row(
    row: SqliteRow,
) -> Result<AgentRuntimeTransitionRecordV1, DomainStoreErrorV1> {
    let record_json: String = row
        .try_get("record_json")
        .map_err(|error| corrupt_row("agent_runtime_transitions", error))?;
    let record: AgentRuntimeTransitionRecordV1 = serde_json::from_str(&record_json)
        .map_err(|error| serialization("agent runtime transition", error))?;
    record.validate()?;
    let stored = (
        row.try_get::<String, _>("operation_id")
            .map_err(|error| corrupt_row("agent_runtime_transitions", error))?,
        row.try_get::<String, _>("idempotency_key")
            .map_err(|error| corrupt_row("agent_runtime_transitions", error))?,
        row.try_get::<String, _>("agent_id")
            .map_err(|error| corrupt_row("agent_runtime_transitions", error))?,
        row.try_get::<String, _>("state")
            .map_err(|error| corrupt_row("agent_runtime_transitions", error))?,
        row.try_get::<i64, _>("journal_revision")
            .map_err(|error| corrupt_row("agent_runtime_transitions", error))?,
        row.try_get::<i64, _>("created_at_ms")
            .map_err(|error| corrupt_row("agent_runtime_transitions", error))?,
        row.try_get::<i64, _>("updated_at_ms")
            .map_err(|error| corrupt_row("agent_runtime_transitions", error))?,
    );
    let projected = (
        record.intent.operation_id.as_str().to_owned(),
        record.intent.idempotency_key.clone(),
        record.intent.source.agent_id.as_str().to_owned(),
        record.state.as_str().to_owned(),
        record.journal_revision,
        record.created_at_ms,
        record.updated_at_ms,
    );
    if stored != projected {
        return Err(storage(
            "corrupt_agent_runtime_transition",
            "transition columns do not match record_json",
        ));
    }
    Ok(record)
}

/// An interaction profile as the store names it, which is its serde name.
pub(crate) fn profile_name(profile: AgentInteractionProfileV1) -> &'static str {
    match profile {
        AgentInteractionProfileV1::NativeCli => "native_cli",
        AgentInteractionProfileV1::StructuredProtocol => "structured_protocol",
    }
}

/// One SQLite read snapshot of an Agent's durable runtime state (#2946).
/// Every field comes from one `BEGIN DEFERRED` transaction, so a concurrent
/// commit cannot split a selection from its binding, or a close from the
/// transition that follows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AgentRuntimeStateSnapshotV1 {
    pub transition: Option<Box<AgentRuntimeTransitionRecordV1>>,
    pub close: Option<Box<AgentRuntimeCloseRecordV1>>,
    pub close_owner: Option<AgentRuntimeCloseOwnerV1>,
    pub transition_follows_close: bool,
    pub selection: Option<Box<AgentRuntimeSelectionV1>>,
    pub authority: Option<Box<AgentRuntimeBindingAuthorityV1>>,
}

pub(crate) async fn read_runtime_state_snapshot(
    pool: &SqlitePool,
    agent_id: &AgentIdV1,
) -> Result<AgentRuntimeStateSnapshotV1, DomainStoreErrorV1> {
    Box::pin(read_runtime_state_snapshot_with_hook(
        pool,
        agent_id,
        || async {},
    ))
    .await
}

async fn read_runtime_state_snapshot_with_hook<F, Fut>(
    pool: &SqlitePool,
    agent_id: &AgentIdV1,
    after_selection: F,
) -> Result<AgentRuntimeStateSnapshotV1, DomainStoreErrorV1>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("read_agent_runtime_state_snapshot", error))?;
    sqlx::query("BEGIN DEFERRED")
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_runtime_state_snapshot", error))?;
    let result = read_runtime_state_snapshot_on(&mut connection, agent_id, after_selection).await;
    finish_transaction(&mut connection, "read_agent_runtime_state_snapshot", result).await
}

async fn read_runtime_state_snapshot_on<F, Fut>(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
    after_selection: F,
) -> Result<AgentRuntimeStateSnapshotV1, DomainStoreErrorV1>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let transition = active_transition_on(connection, agent_id).await?;
    let close = effective_close_for_agent_on(connection, agent_id).await?;
    let (close_owner, transition_follows_close) = match (close.as_ref(), transition.as_ref()) {
        (Some(close), Some(transition)) => {
            let follows = transition_follows_close_on(
                connection,
                &transition.intent.operation_id,
                &close.intent.operation_id,
            )
            .await?;
            let owner = if follows {
                None
            } else {
                Some(close_owner_on(connection, &close.intent.operation_id).await?)
            };
            (owner, follows)
        }
        (Some(close), None) => (
            Some(close_owner_on(connection, &close.intent.operation_id).await?),
            false,
        ),
        (None, _) => (None, false),
    };
    if close.is_some() || transition.is_some() {
        return Ok(AgentRuntimeStateSnapshotV1 {
            transition: transition.map(Box::new),
            close: close.map(Box::new),
            close_owner,
            transition_follows_close,
            selection: None,
            authority: None,
        });
    }
    let Some(selection) = selection_on(connection, agent_id).await? else {
        return Ok(AgentRuntimeStateSnapshotV1 {
            transition: None,
            close: None,
            close_owner: None,
            transition_follows_close: false,
            selection: None,
            authority: None,
        });
    };
    after_selection().await;
    let authority = match selection.interaction_profile {
        AgentInteractionProfileV1::NativeCli => authority_on(connection, agent_id)
            .await?
            .map(|authority| Box::new(AgentRuntimeBindingAuthorityV1::NativeCli { authority })),
        AgentInteractionProfileV1::StructuredProtocol => binding_for_agent_on(connection, agent_id)
            .await?
            .map(|binding| {
                Box::new(AgentRuntimeBindingAuthorityV1::StructuredProtocol { binding })
            }),
    };
    Ok(AgentRuntimeStateSnapshotV1 {
        transition: None,
        close: None,
        close_owner: None,
        transition_follows_close: false,
        selection: Some(Box::new(selection)),
        authority,
    })
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;
    use dure_app::{
        AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1, AGENT_TIMELINE_SCHEMA_VERSION_V1,
        AgentExecutionProfileV1, AgentInteractionBindingV1, AgentInteractionSessionIdV1,
        AgentProviderRuntimeFenceV1, AgentRecordV1, AgentRuntimeTransitionStore,
        AgentTimelineEpochV1, AgentTimelineStore, DomainStore, ProviderIdV1,
        ProviderPermissionModeV1, WorkspaceIdV1,
    };

    #[tokio::test]
    async fn recovery_uses_the_active_index_for_both_transition_reads() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let plan = sqlx::query(AssertSqlSafe(format!(
            "EXPLAIN QUERY PLAN {}",
            recovery_candidates_sql()
        )))
        .bind(true)
        .fetch_all(&store.pool)
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect::<Vec<_>>()
        .join("\n");
        assert_eq!(
            plan.matches("agent_runtime_transitions_active_idx").count(),
            2,
            "{plan}"
        );
        assert!(
            plan.contains("SEARCH transition USING INDEX agent_runtime_transitions_active_idx"),
            "{plan}"
        );
    }

    /// A commit replacing both the selection and its binding on another
    /// account while a runtime state snapshot is mid-read cannot split them:
    /// the snapshot sees one coherent commit (#2946).
    #[tokio::test]
    async fn runtime_state_snapshot_reads_selection_and_binding_from_one_commit() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("application-state.sqlite3"))
            .await
            .unwrap();
        let agent_id = AgentIdV1::new("snapshot-agent").unwrap();
        let provider_id = ProviderIdV1::new("provider.codex").unwrap();
        let project_id = dure_app::ProjectIdV1::new("project-1").unwrap();
        let workspace_id = WorkspaceIdV1::new("workspace-1").unwrap();
        store
            .upsert_project(&dure_app::ProjectRecordV1 {
                project_id: project_id.clone(),
                display_name: "Snapshot project".into(),
                root_path: root.path().to_string_lossy().into_owned(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_workspace(&dure_app::WorkspaceRecordV1 {
                workspace_id: workspace_id.clone(),
                project_id,
                root_path: root.path().to_string_lossy().into_owned(),
                base_commit_sha: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        store
            .upsert_agent(&AgentRecordV1 {
                agent_id: agent_id.clone(),
                workspace_id,
                provider_id: provider_id.clone(),
                display_name: "Snapshot".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .await
            .unwrap();
        let session_id = AgentInteractionSessionIdV1::new("interaction-snapshot-1").unwrap();
        let first_account = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-a".into(),
            credential_generation: Some("gen-a".into()),
        };
        let second_account = AgentExecutionProfileV1::CredentialReference {
            reference_id: "account-b".into(),
            credential_generation: Some("gen-b".into()),
        };
        let first_binding = AgentInteractionBindingV1 {
            schema_version: AGENT_TIMELINE_SCHEMA_VERSION_V1,
            interaction_session_id: session_id.clone(),
            agent_id: agent_id.clone(),
            provider_id: provider_id.clone(),
            execution_profile: first_account.clone(),
            provider_conversation_ref: Some("conv-1".into()),
            runtime: AgentProviderRuntimeFenceV1 {
                runtime_generation: "runtime-1".into(),
                provider_epoch: "epoch-1".into(),
            },
            timeline_epoch: AgentTimelineEpochV1::new("epoch-1").unwrap(),
            binding_revision: 1,
            history_complete: true,
            created_at_ms: 10,
            updated_at_ms: 10,
        };
        store
            .create_agent_interaction(&first_binding)
            .await
            .unwrap();
        let first_selection = AgentRuntimeSelectionV1 {
            schema_version: AGENT_RUNTIME_TRANSITION_SCHEMA_VERSION_V1,
            agent_id: agent_id.clone(),
            provider_id: provider_id.clone(),
            interaction_profile: AgentInteractionProfileV1::StructuredProtocol,
            execution_profile: first_account.clone(),
            permission_mode: ProviderPermissionModeV1::Default,
            model: None,
            effort: None,
            revision: 1,
            selected_by_operation_id: None,
            updated_at_ms: 10,
        };
        store
            .initialize_agent_runtime_selection(&first_selection)
            .await
            .unwrap();

        let writer_store = store.clone();
        let writer_agent = agent_id.clone();
        let writer_session = session_id.clone();
        let writer_account = second_account.clone();
        let snapshot =
            read_runtime_state_snapshot_with_hook(&store.pool, &agent_id, move || async move {
                let mut connection = writer_store.pool.acquire().await.unwrap();
                begin_immediate(&mut connection, "test_concurrent_account_switch")
                    .await
                    .unwrap();
                let op_id = OperationIdV1::new("op-switch-account-2").unwrap();
                let next_selection = AgentRuntimeSelectionV1 {
                    execution_profile: writer_account.clone(),
                    revision: 2,
                    selected_by_operation_id: Some(op_id.clone()),
                    updated_at_ms: 20,
                    ..first_selection.clone()
                };
                sqlx::query(
                    "UPDATE agent_runtime_selections SET revision = 2, selected_by_operation_id = ?1, selection_json = ?2, updated_at_ms = 20 WHERE agent_id = ?3",
                )
                .bind(op_id.as_str())
                .bind(serde_json::to_string(&next_selection).unwrap())
                .bind(writer_agent.as_str())
                .execute(&mut *connection)
                .await
                .unwrap();
                sqlx::query(
                    "UPDATE agent_interaction_sessions SET execution_profile_json = ?1, runtime_generation = 'runtime-2', provider_epoch = 'epoch-2', binding_revision = 2, updated_at_ms = 20 WHERE interaction_session_id = ?2",
                )
                .bind(serde_json::to_string(&writer_account).unwrap())
                .bind(writer_session.as_str())
                .execute(&mut *connection)
                .await
                .unwrap();
                finish_transaction(&mut connection, "test_concurrent_account_switch", Ok(()))
                    .await
                    .unwrap();
            })
            .await
            .unwrap();

        let observed_selection = snapshot.selection.expect("first commit selection");
        let observed_authority = snapshot.authority.expect("first commit authority");
        assert_eq!(observed_selection.revision, 1);
        assert_eq!(observed_selection.execution_profile, first_account);
        observed_authority
            .validate_for_selection(&observed_selection)
            .expect("selection and binding must come from the same commit");

        let after = store.agent_runtime_state_snapshot(&agent_id).await.unwrap();
        let after_selection = after.selection.expect("second commit selection");
        let after_authority = after.authority.expect("second commit authority");
        assert_eq!(after_selection.revision, 2);
        assert_eq!(after_selection.execution_profile, second_account);
        after_authority
            .validate_for_selection(&after_selection)
            .expect("next read observes the coherent second commit");
    }
}
