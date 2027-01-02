use dure_app::{
    AgentClientMessageIdV1, AgentCompletePendingAnswerV1, AgentCompleteTurnEffectV1,
    AgentContinueTurnRequestV1, AgentHistoryHydrationAuthorityV1,
    AgentHistoryHydrationDispositionV1, AgentHistorySnapshotReceiptV1, AgentHistorySnapshotV1,
    AgentInteractionBindingV1, AgentInteractionRequestIdV1, AgentInteractionSessionIdV1,
    AgentPendingAnswerIntentV1, AgentPendingAnswerReceiptV1, AgentPendingAnswerStateV1,
    AgentPendingRequestDraftV1, AgentPendingRequestKindV1, AgentPendingRequestV1,
    AgentPendingSnapshotV1, AgentProviderCursorV1, AgentProviderEventCommitV1, AgentProviderGapV1,
    AgentProviderMessageIdV1, AgentProviderRuntimeFenceV1, AgentRecordV1,
    AgentRuntimeReplacementV1, AgentStartTurnIntentV1, AgentTimelineActiveTurnV1,
    AgentTimelineCommitReceiptV1, AgentTimelineCursorV1, AgentTimelineEpochV1,
    AgentTimelineFailureV1, AgentTimelineItemBodyV1, AgentTimelineItemDraftV1,
    AgentTimelineItemIdV1, AgentTimelineLifecycleStateV1, AgentTimelineLiveTextV1,
    AgentTimelineMessageRoleV1, AgentTimelineMutationV1, AgentTimelinePageV1,
    AgentTimelineReadDirectionV1, AgentTimelineReadRequestV1, AgentTimelineReadV1,
    AgentTimelineRowV1, AgentTimelineStreamIdV1, AgentTimelineTextFragmentV1,
    AgentTimelineTextKindV1, AgentTurnEffectReceiptV1, AgentTurnEffectStateV1, AgentTurnIdV1,
    DomainStoreErrorV1, MAX_AGENT_PENDING_REQUESTS_V1, MAX_AGENT_TIMELINE_LIVE_TEXT_HEADS_V1,
    MAX_AGENT_TIMELINE_TEXT_BYTES_V1, ProviderIdV1,
};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection, SqlitePool};

use crate::agent_queue::{DirectInput, ensure_direct_input_order_on};
use crate::agent_runtime_close::{ensure_open_on, ensure_runtime_binding_write_on};
use crate::error::{corrupt_identifier, corrupt_row, map_sqlx, serialization, storage};
use crate::records::agent_from_row;
use crate::tool_call_input::{clear_running_copy_on, is_same_item};
use crate::write_receipts::outlived_its_receipt;

/// Indexed lifecycle metadata stays derived from the authoritative timeline payload.
pub(crate) const ADD_BODY_TYPE: &str = r#"
ALTER TABLE agent_timeline_rows ADD COLUMN body_type TEXT
GENERATED ALWAYS AS (CASE WHEN json_valid(body_json)
    THEN json_extract(body_json, '$.type') END) VIRTUAL
"#;

pub(crate) const ADD_LIFECYCLE_STATE: &str = r#"
ALTER TABLE agent_timeline_rows ADD COLUMN lifecycle_state TEXT
GENERATED ALWAYS AS (CASE WHEN json_valid(body_json)
    THEN json_extract(body_json, '$.state') END) VIRTUAL
"#;

pub(crate) const CREATE_LIFECYCLE_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS agent_timeline_rows_lifecycle
ON agent_timeline_rows (interaction_session_id, timeline_epoch, lifecycle_state,
    sequence, turn_id, client_message_id)
WHERE body_type = 'lifecycle'
"#;

pub(crate) const CREATE_LIFECYCLE_SEQUENCE_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS agent_timeline_rows_lifecycle_sequence
ON agent_timeline_rows (interaction_session_id, timeline_epoch, sequence, lifecycle_state)
WHERE body_type = 'lifecycle'
"#;

/// The rows of a conversation somebody's message made: few among its tool
/// calls and answers. The reads below name it, so they never walk the others.
pub(crate) const CREATE_USER_MESSAGE_INDEX: &str = r#"
CREATE INDEX IF NOT EXISTS agent_timeline_rows_user_messages
ON agent_timeline_rows (interaction_session_id, timeline_epoch, sequence, turn_id, client_message_id)
WHERE body_type = 'message' AND json_extract(body_json, '$.role') = 'user'
"#;

/// The newest row before ?3 that began or ended a turn, or that a person's
/// message made.
pub(crate) const LATEST_TURN_BOUNDARY_SQL: &str = r#"
SELECT timeline_epoch, sequence, item_id, turn_id, client_message_id,
       provider_message_id, body_json, created_at_ms
FROM agent_timeline_rows
WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence = (
    SELECT MAX(sequence) FROM (
        SELECT * FROM (
            SELECT sequence
            FROM agent_timeline_rows INDEXED BY agent_timeline_rows_lifecycle_sequence
            WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence < ?3
              AND body_type = 'lifecycle'
              AND lifecycle_state IN
                ('turn_started', 'turn_completed', 'turn_failed', 'turn_canceled')
            ORDER BY sequence DESC LIMIT 1
        )
        UNION ALL
        SELECT * FROM (
            SELECT sequence
            FROM agent_timeline_rows INDEXED BY agent_timeline_rows_user_messages
            WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence < ?3
              AND body_type = 'message' AND json_extract(body_json, '$.role') = 'user'
            ORDER BY sequence DESC LIMIT 1
        )
    )
)
"#;

/// The message that a failed turn (?4, or its message ?5) answered: the
/// newest under either ID that the turn took. One its provider refused (its
/// effect failed, and not as unconfirmed, ?6) was never taken. The failure's
/// own message is kept whatever became of it: a start its provider refused
/// is what that failure is about. Its ID and its place come with it: the
/// read goes on below a message its sender deleted ([`failed_input_on`]).
pub(crate) const FAILED_INPUT_SQL: &str = r#"
SELECT json_extract(body_json, '$.markdown'), client_message_id, sequence
FROM agent_timeline_rows AS message INDEXED BY agent_timeline_rows_user_messages
WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence < ?3
  AND (turn_id = ?4 OR client_message_id = ?5)
  AND body_type = 'message' AND json_extract(body_json, '$.role') = 'user'
  AND (client_message_id IS ?5 OR NOT EXISTS (
      SELECT 1 FROM agent_turn_effects AS refused
      WHERE refused.interaction_session_id = ?1
        AND refused.client_message_id = message.client_message_id
        AND refused.state = 'failed'
        AND json_extract(refused.provider_receipt_json, '$.errorCode') IS NOT ?6))
ORDER BY sequence DESC LIMIT 1
"#;

/// The turns with a start and no end after it.
pub(crate) const OPEN_TURNS_SQL: &str = r#"
SELECT started.turn_id, started.client_message_id, started.sequence
FROM agent_timeline_rows AS started INDEXED BY agent_timeline_rows_lifecycle
WHERE started.interaction_session_id = ?1
  AND started.timeline_epoch = ?2
  AND started.client_message_id IS NOT NULL
  AND started.body_type = 'lifecycle'
  AND started.lifecycle_state = 'turn_started'
  AND NOT EXISTS (
    SELECT 1 FROM agent_timeline_rows AS terminal INDEXED BY agent_timeline_rows_lifecycle
    WHERE terminal.interaction_session_id = started.interaction_session_id
      AND terminal.timeline_epoch = started.timeline_epoch
      AND terminal.sequence > started.sequence
      AND terminal.body_type = 'lifecycle'
      AND (terminal.turn_id IS NOT NULL OR terminal.client_message_id IS NOT NULL)
      AND (terminal.turn_id IS NULL OR terminal.turn_id = started.turn_id)
      AND (terminal.client_message_id IS NULL OR terminal.client_message_id = started.client_message_id)
      AND terminal.lifecycle_state IN ('turn_completed', 'turn_failed', 'turn_canceled')
  )
ORDER BY started.sequence
"#;

pub(crate) async fn create(
    pool: &SqlitePool,
    binding: &AgentInteractionBindingV1,
) -> Result<AgentInteractionBindingV1, DomainStoreErrorV1> {
    binding.validate()?;
    if binding.binding_revision != 1 {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "bindingRevision",
            reason: "a new interaction must start at revision 1".into(),
        });
    }
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("create_agent_interaction", error))?;
    let result = create_on(&mut connection, binding).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("create_agent_interaction", error))?;
    Ok(result)
}

async fn create_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<AgentInteractionBindingV1, DomainStoreErrorV1> {
    ensure_runtime_binding_write_on(connection, &binding.agent_id).await?;
    if let Some(existing) = binding_on(connection, &binding.interaction_session_id).await? {
        if same_interaction_binding(&existing, binding) {
            return Ok(existing);
        }
        return Err(identity_conflict(
            "agent_interaction",
            binding.interaction_session_id.as_str(),
            "interaction session ID was replayed with different immutable input",
        ));
    }
    let provider_id =
        sqlx::query_scalar::<_, String>("SELECT provider_id FROM agents WHERE agent_id = ?1")
            .bind(binding.agent_id.as_str())
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx("create_agent_interaction", error))?
            .ok_or_else(|| DomainStoreErrorV1::NotFound {
                entity: "agent",
                id: binding.agent_id.to_string(),
            })?;
    if provider_id != binding.provider_id.as_str() {
        return Err(identity_conflict(
            "agent_interaction_provider",
            binding.interaction_session_id.as_str(),
            "provider must match the durable Agent record",
        ));
    }
    let execution_profile_json = encode("agent_execution_profile", &binding.execution_profile)?;
    sqlx::query(
        r#"
        INSERT INTO agent_interaction_sessions (
            interaction_session_id, schema_version, agent_id, provider_id,
            execution_profile_json, provider_conversation_ref, runtime_generation,
            provider_epoch, timeline_epoch, binding_revision, history_complete,
            created_at_ms, updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(i64::from(binding.schema_version))
    .bind(binding.agent_id.as_str())
    .bind(binding.provider_id.as_str())
    .bind(execution_profile_json)
    .bind(&binding.provider_conversation_ref)
    .bind(&binding.runtime.runtime_generation)
    .bind(&binding.runtime.provider_epoch)
    .bind(binding.timeline_epoch.as_str())
    .bind(binding.binding_revision)
    .bind(binding.history_complete)
    .bind(binding.created_at_ms)
    .bind(binding.updated_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("create_agent_interaction", error))?;
    insert_provider_stream(
        connection,
        &binding.interaction_session_id,
        &binding.runtime,
    )
    .await?;
    Ok(binding.clone())
}

pub(crate) async fn binding(
    pool: &SqlitePool,
    interaction_session_id: &AgentInteractionSessionIdV1,
) -> Result<Option<AgentInteractionBindingV1>, DomainStoreErrorV1> {
    let mut connection = pool
        .begin()
        .await
        .map_err(|error| map_sqlx("read_agent_interaction", error))?;
    let result = binding_on(&mut connection, interaction_session_id).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("read_agent_interaction", error))?;
    Ok(result)
}

pub(crate) async fn binding_for_agent(
    pool: &SqlitePool,
    agent_id: &dure_app::AgentIdV1,
) -> Result<Option<AgentInteractionBindingV1>, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("read_agent_interaction_for_agent", error))?;
    binding_for_agent_on(&mut connection, agent_id).await
}

pub(crate) async fn binding_for_agent_on(
    connection: &mut SqliteConnection,
    agent_id: &dure_app::AgentIdV1,
) -> Result<Option<AgentInteractionBindingV1>, DomainStoreErrorV1> {
    let row = sqlx::query(
        r#"
        SELECT schema_version, interaction_session_id, agent_id, provider_id,
               execution_profile_json, provider_conversation_ref, runtime_generation,
               provider_epoch, timeline_epoch, binding_revision, history_complete,
               created_at_ms, updated_at_ms
        FROM agent_interaction_sessions
        WHERE agent_id = ?1
        "#,
    )
    .bind(agent_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_interaction_for_agent", error))?;
    row.map(binding_from_row).transpose()
}

pub(crate) async fn bindings_after(
    pool: &SqlitePool,
    after: Option<&AgentInteractionSessionIdV1>,
    limit: usize,
) -> Result<Vec<AgentInteractionBindingV1>, DomainStoreErrorV1> {
    let limit = i64::try_from(limit)
        .map_err(|_| storage("read_agent_interactions", "the page limit is too large"))?;
    let rows = sqlx::query(
        r#"
        SELECT schema_version, interaction_session_id, agent_id, provider_id,
               execution_profile_json, provider_conversation_ref, runtime_generation,
               provider_epoch, timeline_epoch, binding_revision, history_complete,
               created_at_ms, updated_at_ms
        FROM agent_interaction_sessions
        WHERE ?1 IS NULL OR interaction_session_id > ?1
        ORDER BY interaction_session_id
        LIMIT ?2
        "#,
    )
    .bind(after.map(AgentInteractionSessionIdV1::as_str))
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(|error| map_sqlx("read_agent_interactions", error))?;
    rows.into_iter().map(binding_from_row).collect()
}

/// See [`crate::SqliteDomainStore::possible_chat_agents`].
pub(crate) async fn possible_chat_agents(
    pool: &SqlitePool,
) -> Result<Vec<AgentRecordV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(
        r#"
        SELECT agent.agent_id, agent.workspace_id, agent.provider_id, agent.display_name,
               agent.created_at_ms, agent.updated_at_ms
        FROM agent_interaction_sessions AS conversation
        JOIN agents AS agent ON agent.agent_id = conversation.agent_id
        LEFT JOIN agent_runtime_selections AS selection
          ON selection.agent_id = conversation.agent_id
        WHERE EXISTS (
            SELECT 1 FROM agent_runtime_transitions AS change
            WHERE change.agent_id = conversation.agent_id
              AND change.state NOT IN ('committed', 'source_retained', 'superseded')
              AND 'structured_protocol' IN (
                  json_extract(change.record_json, '$.intent.source.interactionProfile'),
                  json_extract(change.record_json, '$.intent.targetInteractionProfile')
              )
        ) OR (
            selection.interaction_profile = 'structured_protocol'
            AND NOT EXISTS (
                SELECT 1 FROM agent_runtime_closes AS stop
                WHERE stop.agent_id = conversation.agent_id
                  AND stop.state != 'source_retained'
                  AND stop.state = 'stopped'
                  AND CAST(json_extract(stop.record_json, '$.intent.source.revision') AS INTEGER)
                      = selection.revision
            )
        )
        ORDER BY agent.agent_id
        "#,
    )
    .fetch_all(pool)
    .await
    .map_err(|error| map_sqlx("read_possible_chat_agents", error))?;
    rows.into_iter().map(agent_from_row).collect()
}

/// What names one row of a timeline.
#[derive(Clone, Copy, Debug)]
pub enum AgentTimelineRowKey<'a> {
    Sequence(i64),
    Item(&'a str),
}

pub(crate) async fn row_time(
    pool: &SqlitePool,
    interaction_session_id: &AgentInteractionSessionIdV1,
    timeline_epoch: &AgentTimelineEpochV1,
    row: AgentTimelineRowKey<'_>,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    let (sequence, item_id) = match row {
        AgentTimelineRowKey::Sequence(sequence) => (Some(sequence), None),
        AgentTimelineRowKey::Item(item_id) => (None, Some(item_id)),
    };
    sqlx::query_scalar(
        r#"
        SELECT created_at_ms
        FROM agent_timeline_rows
        WHERE interaction_session_id = ?1
          AND timeline_epoch = ?2
          AND (sequence = ?3 OR item_id = ?4)
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(timeline_epoch.as_str())
    .bind(sequence)
    .bind(item_id)
    .fetch_optional(pool)
    .await
    .map_err(|error| map_sqlx("read_agent_timeline_row_time", error))
}

/// One row of a conversation's timeline as far as its activity time reads it
/// (`dure_phone_hub::row_state::chat_activity_at`): the kind of row, a
/// lifecycle row's state, and when it was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentTimelineMark {
    pub kind: String,
    pub state: Option<String>,
    pub created_at_ms: i64,
}

/// The newest `limit` rows of one timeline of a conversation, newest first.
pub(crate) async fn tail_marks(
    pool: &SqlitePool,
    interaction_session_id: &AgentInteractionSessionIdV1,
    timeline_epoch: &AgentTimelineEpochV1,
    limit: u32,
) -> Result<Vec<AgentTimelineMark>, DomainStoreErrorV1> {
    let rows = sqlx::query(
        r#"
        SELECT json_extract(body_json, '$.type') AS kind,
               json_extract(body_json, '$.state') AS state,
               created_at_ms
        FROM agent_timeline_rows
        WHERE interaction_session_id = ?1
          AND timeline_epoch = ?2
        ORDER BY sequence DESC
        LIMIT ?3
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(timeline_epoch.as_str())
    .bind(i64::from(limit))
    .fetch_all(pool)
    .await
    .map_err(|error| map_sqlx("read_agent_timeline_tail_marks", error))?;
    rows.into_iter()
        .map(|row| {
            let corrupt = |error| corrupt_row("agent_timeline_rows", error);
            Ok(AgentTimelineMark {
                kind: row
                    .try_get::<Option<String>, _>("kind")
                    .map_err(corrupt)?
                    .unwrap_or_default(),
                state: row.try_get("state").map_err(corrupt)?,
                created_at_ms: row.try_get("created_at_ms").map_err(corrupt)?,
            })
        })
        .collect()
}

impl crate::SqliteDomainStore {
    /// The same lifecycle index as the completed-turn read below. A failed
    /// or canceled turn still has its start, however old that row is.
    pub async fn latest_agent_turn_started(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<Option<i64>, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT sequence FROM agent_timeline_rows
            WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND body_type = 'lifecycle'
            AND lifecycle_state = 'turn_started' ORDER BY sequence DESC LIMIT 1",
        )
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| map_sqlx("read_agent_latest_turn_started", e))
    }
}

// Point-seeks the newest finished turn via agent_timeline_rows_lifecycle
// without walking or parsing intervening timeline rows (#2083).
pub(crate) const LATEST_TURN_COMPLETED_SQL: &str = r#"
SELECT rows.timeline_epoch, rows.sequence
FROM agent_timeline_rows AS rows
WHERE rows.interaction_session_id = ?1
  AND rows.timeline_epoch = (
      SELECT sessions.timeline_epoch
      FROM agent_interaction_sessions AS sessions
      WHERE sessions.interaction_session_id = ?1
  )
  AND rows.body_type = 'lifecycle'
  AND rows.lifecycle_state = 'turn_completed'
ORDER BY rows.sequence DESC
LIMIT 1
"#;

/// Point-seeks the newest `turn_completed` lifecycle row of the current
/// timeline via `agent_timeline_rows_lifecycle`, without walking newer rows.
pub(crate) async fn latest_turn_completed(
    pool: &SqlitePool,
    interaction_session_id: &AgentInteractionSessionIdV1,
) -> Result<Option<AgentTimelineCursorV1>, DomainStoreErrorV1> {
    let row = sqlx::query(LATEST_TURN_COMPLETED_SQL)
        .bind(interaction_session_id.as_str())
        .fetch_optional(pool)
        .await
        .map_err(|error| map_sqlx("read_agent_latest_turn_completed", error))?;
    row.map(|row| {
        Ok(AgentTimelineCursorV1 {
            epoch: parse_id(
                "agent_timeline_rows.timeline_epoch",
                row.try_get("timeline_epoch")
                    .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
                AgentTimelineEpochV1::new,
            )?,
            sequence: row
                .try_get("sequence")
                .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
        })
    })
    .transpose()
}

/// Runtime replacement is the durable proof that every still-open turn can
/// never receive its terminal row: exactly one provider serves the session, so
/// replacing it orphans whatever it left running. Converge those turns here,
/// inside the replacement transaction, instead of letting projections carry an
/// immortal "running" turn (a pane once counted a dead Bash tool for 32+
/// minutes and its interrupt had no live provider to land on).
async fn converge_open_turns_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    replaced_at_ms: i64,
) -> Result<Vec<CutTurn>, DomainStoreErrorV1> {
    let open_turns = sqlx::query(OPEN_TURNS_SQL)
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| map_sqlx("replace_agent_interaction_runtime", error))?;
    let mut cut = Vec::with_capacity(open_turns.len());
    for row in open_turns {
        let turn_id: Option<String> = row.get("turn_id");
        let client_message_id: String = row.get("client_message_id");
        let started_sequence: i64 = row.get("sequence");
        let client_message_id = AgentClientMessageIdV1::new(client_message_id)
            .map_err(|error| storage("turn_convergence_identity", error.to_string()))?;
        let turn_id = turn_id
            .map(AgentTurnIdV1::new)
            .transpose()
            .map_err(|error| storage("turn_convergence_identity", error.to_string()))?;
        // The person had asked this turn to stop and its provider never did
        // (#3633): it ends as they asked, and is no cut turn to give again.
        let stopped = match &turn_id {
            Some(turn) => crate::agent_turn_stop::asked_on(connection, binding, turn).await?,
            None => false,
        };
        let draft = AgentTimelineItemDraftV1 {
            item_id: stable_item_id(
                "turn-converged",
                &(
                    binding.interaction_session_id.clone(),
                    client_message_id.clone(),
                ),
            )?,
            turn_id,
            client_message_id: Some(client_message_id.clone()),
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Lifecycle {
                state: if stopped {
                    AgentTimelineLifecycleStateV1::TurnCanceled
                } else {
                    AgentTimelineLifecycleStateV1::TurnFailed
                },
                detail: (!stopped).then(|| {
                    dure_app::AgentTurnFailureReasonV1::RuntimeReplaced
                        .as_token()
                        .into()
                }),
            },
            created_at_ms: replaced_at_ms,
        };
        append_item_on(connection, binding, &draft).await?;
        cut.push(CutTurn {
            message: client_message_id,
            started_sequence,
            failure: draft.item_id,
            stopped,
        });
    }
    Ok(cut)
}

/// A turn its runtime's replacement ended: the message that began it, the
/// sequence of its start, the row that closes it, and whether that row says
/// stopped, as the person had asked (#3633), where it otherwise says cut.
pub(crate) struct CutTurn {
    pub(crate) message: AgentClientMessageIdV1,
    pub(crate) started_sequence: i64,
    pub(crate) failure: AgentTimelineItemIdV1,
    pub(crate) stopped: bool,
}

// While prepared, the otherwise empty receipt slot is private to the store.
// A process nonce distinguishes a reattach from a new backend, even on the
// same runtime. A direct CLI send and background input can both lack origin.
static OWNER: std::sync::LazyLock<i64> = std::sync::LazyLock::new(|| {
    use std::hash::BuildHasher;
    std::hash::RandomState::new().hash_one(std::process::id()) as i64
});

pub(crate) async fn recover_turn_effects(
    pool: &SqlitePool,
    binding: &AgentInteractionBindingV1,
    at_ms: i64,
    queues_steers: bool,
    provider_idle: bool,
) -> Result<(), DomainStoreErrorV1> {
    let error = |e| map_sqlx("recover_agent_turn_effects", e);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.map_err(error)?;
    validate_current_runtime(&mut tx, &binding.interaction_session_id, &binding.runtime).await?;
    settle_prepared_on(
        &mut tx,
        binding,
        at_ms,
        Recovery::Attach {
            queues_steers,
            provider_idle,
        },
    )
    .await?;
    tx.commit().await.map_err(error)
}

pub(crate) async fn has_abandoned_queued_start(
    pool: &SqlitePool,
    binding: &AgentInteractionBindingV1,
    client_message_id: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|e| map_sqlx("read_abandoned_queued_start", e))?;
    let abandoned_prepared = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT 1 FROM agent_turn_effects
        WHERE interaction_session_id = ?1 AND client_message_id = ?2
          AND runtime_generation = ?3 AND provider_epoch = ?4
          AND state = 'prepared'
          AND json_extract(provider_receipt_json, '$.owner') IS NOT ?5
          AND json_extract(provider_receipt_json, '$.batchPrimary') IS NULL
        LIMIT 1
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(client_message_id.as_str())
    .bind(&binding.runtime.runtime_generation)
    .bind(&binding.runtime.provider_epoch)
    .bind(*OWNER)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|e| map_sqlx("read_abandoned_queued_start", e))?
    .is_some();
    if !abandoned_prepared {
        return Ok(false);
    }
    Ok(crate::agent_queue::receipt_on(
        &mut connection,
        &binding.interaction_session_id,
        client_message_id,
    )
    .await?
    .is_some_and(|queued| queued.state == dure_app::AgentQueuedTurnStateV1::Dispatched))
}

enum Recovery {
    Attach {
        queues_steers: bool,
        provider_idle: bool,
    },
    Replace {
        continues: bool,
    },
}

pub(crate) const PREPARED_CLAIMS_SQL: &str = r#"
        SELECT client_message_id, json_extract(provider_receipt_json, '$.background'), timeline_sequence
        FROM agent_turn_effects
        WHERE interaction_session_id = ?1 AND runtime_generation = ?2 AND provider_epoch = ?3
          AND state = 'prepared' AND (?4 OR json_extract(provider_receipt_json, '$.owner') IS NOT ?5)
          AND json_extract(provider_receipt_json, '$.batchPrimary') IS NULL
        "#;

pub(crate) const HAS_TURN_STARTED_SQL: &str = "SELECT 1 FROM agent_timeline_rows INDEXED BY agent_timeline_rows_lifecycle \
     WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND body_type = 'lifecycle' \
       AND lifecycle_state = 'turn_started' AND turn_id = ?3 AND client_message_id = ?4 LIMIT 1";

pub(crate) async fn has_turn_started_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, i64>(HAS_TURN_STARTED_SQL)
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(intent.turn_id.as_str())
        .bind(intent.client_message_id.as_str())
        .fetch_optional(connection)
        .await
        .map(|row| row.is_some())
        .map_err(|error| map_sqlx("read_turn_started", error))
}

async fn settle_prepared_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    at_ms: i64,
    recovery: Recovery,
) -> Result<(), DomainStoreErrorV1> {
    let replacing = matches!(recovery, Recovery::Replace { .. });
    let (queues_steers, continues, provider_idle) = match recovery {
        Recovery::Attach {
            queues_steers,
            provider_idle,
        } => (queues_steers, true, provider_idle),
        // Replacement can precede attach. The launch journal still tells
        // where the old provider took its input, even after an update.
        Recovery::Replace { continues } => {
            let cloud = crate::agent_spawn::runs_in_cloud_on(connection, &binding.agent_id).await?;
            (cloud, continues, false)
        }
    };
    let session = &binding.interaction_session_id;
    let mut rows = sqlx::query_as::<_, (String, Option<bool>, i64)>(PREPARED_CLAIMS_SQL)
        .bind(session.as_str())
        .bind(&binding.runtime.runtime_generation)
        .bind(&binding.runtime.provider_epoch)
        .bind(replacing)
        .bind(*OWNER)
        .fetch_all(&mut *connection)
        .await
        .map_err(|e| map_sqlx("recover_agent_turn_effects", e))?;
    // Only the outstanding claims need ordering. The primary key finds
    // the session, but does not order its effects by timeline sequence.
    rows.sort_unstable_by_key(|row| row.2);
    for (id, background, _) in rows {
        let id = AgentClientMessageIdV1::new(id)
            .map_err(|e| corrupt_identifier("client_message_id", e))?;
        let mut effect = turn_effect_on(connection, session, &id)
            .await?
            .ok_or_else(|| storage("turn_effect_lost", "prepared turn effect disappeared"))?;
        let is_start = has_turn_started_on(connection, binding, &effect.intent).await?;
        let queued_start = is_start
            && crate::agent_queue::receipt_on(connection, session, &id)
                .await?
                .is_some_and(|queued| queued.state == dure_app::AgentQueuedTurnStateV1::Dispatched);
        // A start written before sending is indistinguishable from a live
        // turn until the provider reports idle. Direct starts have no claim
        // to return and retain their original uncertain outcome.
        let mut retry = continues && !queues_steers;
        if is_start && retry {
            retry = queued_start
                && (replacing
                    || (provider_idle
                        && close_unconfirmed_start_turn_on(
                            connection, binding, &effect, at_ms, true,
                        )
                        .await?
                        .is_some()));
        }
        let sent = if is_start {
            None
        } else {
            crate::agent_queued_steer::drain_sender_on(connection, binding, &effect.intent).await?
        };
        // Older backends marked all non-person drains as background. A
        // surviving sender mark takes precedence over that private bit.
        // A legacy handover claim can also carry the background bit.
        // Preserve its failed local dispatch, but leave any resend to the
        // handover action, which requires the person's confirmation.
        let handover = queued_start
            && background == Some(true)
            && crate::agent_queued_steer::is_context_action_input(
                id.as_str(),
                crate::agent_queued_steer::active_context_input_id_on(connection, session)
                    .await?
                    .as_deref(),
            );
        let own = sent.map_or(background == Some(true) && !handover, |sent| !sent);
        effect.state = if handover && continues && !queues_steers {
            AgentTurnEffectStateV1::Failed
        } else {
            AgentTurnEffectStateV1::Uncertain
        };
        effect.updated_at_ms = at_ms;
        if queued_start
            || sent == Some(true)
            || (own && retry)
            || (!is_start && queues_steers && (sent.is_some() || background.is_some()))
        {
            effect.provider_receipt = Some(serde_json::json!({
                "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            }));
        }
        write_turn_outcome_on(connection, binding, &mut effect, false, own, true, retry).await?;
    }
    Ok(())
}

pub(crate) async fn replace_runtime(
    pool: &SqlitePool,
    replacement: &AgentRuntimeReplacementV1,
) -> Result<AgentInteractionBindingV1, DomainStoreErrorV1> {
    replacement.validate()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("replace_agent_interaction_runtime", error))?;
    let result = replace_runtime_on(&mut connection, replacement).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("replace_agent_interaction_runtime", error))?;
    Ok(result)
}

async fn replace_runtime_on(
    connection: &mut SqliteConnection,
    replacement: &AgentRuntimeReplacementV1,
) -> Result<AgentInteractionBindingV1, DomainStoreErrorV1> {
    let current = required_binding(connection, &replacement.interaction_session_id).await?;
    ensure_runtime_binding_write_on(connection, &current.agent_id).await?;
    let replay_revision = replacement
        .expected_binding_revision
        .checked_add(1)
        .ok_or_else(|| storage("binding_revision_exhausted", "binding revision overflow"))?;
    if current.binding_revision == replay_revision
        && current.runtime == replacement.target
        && current.execution_profile == replacement.target_execution_profile
        && current.provider_conversation_ref == replacement.provider_conversation_ref
        && replacement
            .target_provider_id
            .as_ref()
            .is_none_or(|provider| provider == &current.provider_id)
    {
        let retired_source = sqlx::query_scalar::<_, i64>(
            r#"
            SELECT COUNT(*) FROM agent_provider_streams
            WHERE interaction_session_id = ?1
              AND runtime_generation = ?2
              AND provider_epoch = ?3
              AND retired_at_ms IS NOT NULL
            "#,
        )
        .bind(replacement.interaction_session_id.as_str())
        .bind(&replacement.source.runtime_generation)
        .bind(&replacement.source.provider_epoch)
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("replace_agent_interaction_runtime", error))?;
        if retired_source == 1 {
            return Ok(current);
        }
    }
    if current.binding_revision != replacement.expected_binding_revision
        || current.runtime != replacement.source
        || current.execution_profile != replacement.source_execution_profile
    {
        return Err(identity_conflict(
            "agent_interaction_runtime",
            replacement.interaction_session_id.as_str(),
            "source runtime and binding revision must match the current binding",
        ));
    }
    let prior_target = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*) FROM agent_provider_streams
        WHERE interaction_session_id = ?1 AND runtime_generation = ?2
        "#,
    )
    .bind(replacement.interaction_session_id.as_str())
    .bind(&replacement.target.runtime_generation)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("replace_agent_interaction_runtime", error))?;
    if prior_target != 0 {
        return Err(identity_conflict(
            "agent_interaction_runtime",
            replacement.interaction_session_id.as_str(),
            "target runtime generation has already been used",
        ));
    }
    let next_revision = replay_revision;
    // A replacement that resumes another conversation opens a new, empty
    // timeline epoch whose history the target seeds.
    let handover = replacement.provider_conversation_ref.is_none()
        && replacement.target_provider_id.is_none()
        && current.provider_conversation_ref.is_some()
        && crate::agent_queue::context::held(connection, &current.interaction_session_id, true)
            .await?;
    // The Agent's own provider takes over the Chat another one had (#2857): it
    // goes back after a move that could not settle, or it moved in a terminal
    // since and opens as a Chat again.
    let moving =
        crate::agent_runtime_transition::active_transition_on(connection, &current.agent_id)
            .await?
            .map(|moving| moving.intent);
    let from_terminal = moving.as_ref().is_some_and(|moving| {
        matches!(
            moving.source_authority,
            dure_app::AgentRuntimeBindingAuthorityV1::NativeCli { .. }
        )
    });
    let own = moving.filter(|moving| {
        replacement
            .target_provider_id
            .as_ref()
            .is_some_and(|provider| {
                *provider != current.provider_id && moving.source.provider_id == *provider
            })
    });
    if replacement.target_provider_id.is_some()
        && replacement.provider_conversation_ref.is_some()
        && own.is_none()
    {
        return Err(identity_conflict(
            "agent_interaction_runtime",
            replacement.interaction_session_id.as_str(),
            "another provider starts a new provider conversation",
        ));
    }
    // This timeline holds the conversation it goes back to, and the other
    // provider added nothing to it. A terminal's conversation is not in here.
    let goes_back = own.filter(|_| !from_terminal);
    if let Some(moving) = &goes_back {
        let at_ms = replacement.replaced_at_ms;
        let source = &moving.source.provider_id;
        crate::agent_queue::withdraw_handover_on(connection, &current, source, at_ms).await?;
    }
    let target_timeline_epoch = if handover {
        current.new_timeline_epoch(&replacement.target, "")?
    } else if goes_back.is_some() {
        current.timeline_epoch.clone()
    } else {
        current.replacement_timeline_epoch(
            replacement.provider_conversation_ref.as_deref(),
            &replacement.target,
        )?
    };
    let opens_timeline = target_timeline_epoch != current.timeline_epoch;
    // An Agent in a terminal has no queue: what waits was sent during the switch
    // to this Chat, and it runs here (#1365).
    if opens_timeline && !handover && !from_terminal {
        crate::agent_queue::cancel_pending_on(connection, &current, replacement.replaced_at_ms)
            .await?;
    }
    sqlx::query(
        r#"
        UPDATE agent_provider_streams SET retired_at_ms = ?4
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND retired_at_ms IS NULL
        "#,
    )
    .bind(replacement.interaction_session_id.as_str())
    .bind(&replacement.source.runtime_generation)
    .bind(&replacement.source.provider_epoch)
    .bind(replacement.replaced_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("replace_agent_interaction_runtime", error))?;
    sqlx::query(
        r#"
        UPDATE agent_pending_requests
        SET state = 'stale', updated_at_ms = MAX(updated_at_ms, ?4)
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND state = 'pending'
        "#,
    )
    .bind(replacement.interaction_session_id.as_str())
    .bind(&replacement.source.runtime_generation)
    .bind(&replacement.source.provider_epoch)
    .bind(replacement.replaced_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("replace_agent_interaction_runtime", error))?;
    mark_prepared_pending_answers_uncertain_on(
        connection,
        &replacement.interaction_session_id,
        &replacement.source,
        None,
        replacement.replaced_at_ms,
        "replace_agent_interaction_runtime",
    )
    .await?;
    keep_streamed_text_on(connection, &current, replacement.replaced_at_ms).await?;
    let cut = converge_open_turns_on(connection, &current, replacement.replaced_at_ms).await?;
    // A conversation that goes on is given back the messages its provider
    // never read (#3633). One that resumes another conversation is not: a prompt
    // written for one is never sent into another.
    // One turn runs at a time, whose start a runtime may write again: where
    // the turns of several messages stood open, none is read as unread. Nor
    // is any where the person had asked a turn to stop.
    if !opens_timeline
        && let Some(turn) = cut.first()
        && cut
            .iter()
            .all(|other| other.message == turn.message && !other.stopped)
    {
        crate::agent_queued_steer::requeue_unread_on(
            connection,
            &current,
            turn,
            replacement.replaced_at_ms,
        )
        .await?;
    }
    settle_prepared_on(
        connection,
        &current,
        replacement.replaced_at_ms,
        Recovery::Replace {
            continues: !opens_timeline,
        },
    )
    .await?;
    sqlx::query("DELETE FROM agent_timeline_live_text WHERE interaction_session_id = ?1")
        .bind(replacement.interaction_session_id.as_str())
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("replace_agent_interaction_runtime", error))?;
    let target_execution_profile = encode(
        "agent_execution_profile",
        &replacement.target_execution_profile,
    )?;
    // Another provider's runtime starts a new conversation with no history
    // of its own: the earlier provider's rows stay in this epoch, and
    // nothing is seeded after them (#2857).
    sqlx::query(
        r#"
        UPDATE agent_interaction_sessions SET
            provider_conversation_ref = ?2,
            runtime_generation = ?3,
            provider_epoch = ?4,
            binding_revision = ?5,
            updated_at_ms = ?6,
            execution_profile_json = ?7,
            timeline_epoch = ?8,
            history_complete = CASE
                WHEN ?9 THEN 0
                WHEN ?10 IS NOT NULL THEN 1
                ELSE history_complete
            END,
            provider_id = COALESCE(?10, provider_id)
        WHERE interaction_session_id = ?1
        "#,
    )
    .bind(replacement.interaction_session_id.as_str())
    .bind(&replacement.provider_conversation_ref)
    .bind(&replacement.target.runtime_generation)
    .bind(&replacement.target.provider_epoch)
    .bind(next_revision)
    .bind(replacement.replaced_at_ms)
    .bind(target_execution_profile)
    .bind(target_timeline_epoch.as_str())
    .bind(opens_timeline && !handover)
    .bind(
        replacement
            .target_provider_id
            .as_ref()
            .map(dure_app::ProviderIdV1::as_str),
    )
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("replace_agent_interaction_runtime", error))?;
    insert_provider_stream(
        connection,
        &replacement.interaction_session_id,
        &replacement.target,
    )
    .await?;
    let target = required_binding(connection, &replacement.interaction_session_id).await?;
    if handover {
        crate::agent_goals::continue_handover_on(connection, &current, &target).await?;
    }
    Ok(target)
}

pub(crate) async fn provider_cursor(
    pool: &SqlitePool,
    interaction_session_id: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
) -> Result<AgentProviderCursorV1, DomainStoreErrorV1> {
    runtime.validate()?;
    let mut connection = pool
        .begin()
        .await
        .map_err(|error| map_sqlx("read_agent_provider_cursor", error))?;
    let result = async {
        validate_current_runtime(&mut connection, interaction_session_id, runtime).await?;
        provider_cursor_on(&mut connection, interaction_session_id, runtime).await
    }
    .await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("read_agent_provider_cursor", error))?;
    Ok(result)
}

async fn insert_provider_stream(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        r#"
        INSERT INTO agent_provider_streams (
            interaction_session_id, runtime_generation, provider_epoch,
            committed_through_sequence, pending_snapshot_through_sequence, retired_at_ms
        ) VALUES (?1, ?2, ?3, 0, 0, NULL)
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(&runtime.runtime_generation)
    .bind(&runtime.provider_epoch)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("create_agent_provider_stream", error))?;
    Ok(())
}

pub(crate) async fn binding_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
) -> Result<Option<AgentInteractionBindingV1>, DomainStoreErrorV1> {
    let row = sqlx::query(
        r#"
        SELECT schema_version, interaction_session_id, agent_id, provider_id,
               execution_profile_json, provider_conversation_ref, runtime_generation,
               provider_epoch, timeline_epoch, binding_revision, history_complete,
               created_at_ms, updated_at_ms
        FROM agent_interaction_sessions
        WHERE interaction_session_id = ?1
        "#,
    )
    .bind(interaction_session_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_interaction", error))?;
    row.map(binding_from_row).transpose()
}

pub(crate) async fn required_binding(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
) -> Result<AgentInteractionBindingV1, DomainStoreErrorV1> {
    binding_on(connection, interaction_session_id)
        .await?
        .ok_or_else(|| DomainStoreErrorV1::NotFound {
            entity: "agent_interaction",
            id: interaction_session_id.to_string(),
        })
}

pub(crate) fn binding_from_row(
    row: sqlx::sqlite::SqliteRow,
) -> Result<AgentInteractionBindingV1, DomainStoreErrorV1> {
    let execution_profile_json: String = row
        .try_get("execution_profile_json")
        .map_err(|error| corrupt_row("agent_interaction_sessions", error))?;
    let record = AgentInteractionBindingV1 {
        schema_version: stored_schema(&row, "agent_interaction_sessions")?,
        interaction_session_id: parse_id(
            "agent_interaction_sessions.interaction_session_id",
            row.try_get("interaction_session_id")
                .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
            AgentInteractionSessionIdV1::new,
        )?,
        agent_id: parse_id(
            "agent_interaction_sessions.agent_id",
            row.try_get("agent_id")
                .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
            dure_app::AgentIdV1::new,
        )?,
        provider_id: parse_id(
            "agent_interaction_sessions.provider_id",
            row.try_get("provider_id")
                .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
            ProviderIdV1::new,
        )?,
        execution_profile: decode("agent_execution_profile", &execution_profile_json)?,
        provider_conversation_ref: row
            .try_get("provider_conversation_ref")
            .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: row
                .try_get("runtime_generation")
                .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
            provider_epoch: row
                .try_get("provider_epoch")
                .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
        },
        timeline_epoch: parse_id(
            "agent_interaction_sessions.timeline_epoch",
            row.try_get("timeline_epoch")
                .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
            AgentTimelineEpochV1::new,
        )?,
        binding_revision: row
            .try_get("binding_revision")
            .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
        history_complete: row
            .try_get("history_complete")
            .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
        created_at_ms: row
            .try_get("created_at_ms")
            .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
        updated_at_ms: row
            .try_get("updated_at_ms")
            .map_err(|error| corrupt_row("agent_interaction_sessions", error))?,
    };
    record
        .validate()
        .map_err(|error| storage("corrupt_agent_interaction", error.to_string()))?;
    Ok(record)
}

pub(crate) async fn validate_current_runtime(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
) -> Result<AgentInteractionBindingV1, DomainStoreErrorV1> {
    let binding = required_binding(connection, interaction_session_id).await?;
    if binding.runtime != *runtime {
        return Err(identity_conflict(
            "agent_interaction_runtime",
            interaction_session_id.as_str(),
            "runtime generation and provider epoch are stale",
        ));
    }
    Ok(binding)
}

async fn provider_cursor_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
) -> Result<AgentProviderCursorV1, DomainStoreErrorV1> {
    let committed_through_sequence = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT committed_through_sequence FROM agent_provider_streams
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND retired_at_ms IS NULL
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(&runtime.runtime_generation)
    .bind(&runtime.provider_epoch)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_provider_cursor", error))?
    .ok_or_else(|| {
        identity_conflict(
            "agent_provider_stream",
            interaction_session_id.as_str(),
            "current runtime has no active provider stream",
        )
    })?;
    Ok(AgentProviderCursorV1 {
        runtime: runtime.clone(),
        committed_through_sequence,
    })
}

fn identity_conflict(
    entity: &'static str,
    id: &str,
    reason: impl Into<String>,
) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::IdentityConflict {
        entity,
        id: id.into(),
        reason: reason.into(),
    }
}

fn stored_schema(
    row: &sqlx::sqlite::SqliteRow,
    table: &'static str,
) -> Result<u16, DomainStoreErrorV1> {
    u16::try_from(
        row.try_get::<i64, _>("schema_version")
            .map_err(|error| corrupt_row(table, error))?,
    )
    .map_err(|_| {
        storage(
            "corrupt_schema_version",
            format!("{table} schema is outside u16"),
        )
    })
}

fn parse_id<T, E>(
    field: &'static str,
    value: String,
    constructor: impl FnOnce(String) -> Result<T, E>,
) -> Result<T, DomainStoreErrorV1>
where
    E: std::fmt::Display,
{
    constructor(value).map_err(|error| corrupt_identifier(field, error))
}

fn encode<T: Serialize>(entity: &'static str, value: &T) -> Result<String, DomainStoreErrorV1> {
    serde_json::to_string(value).map_err(|error| serialization(entity, error))
}

fn decode<T: serde::de::DeserializeOwned>(
    entity: &'static str,
    source: &str,
) -> Result<T, DomainStoreErrorV1> {
    serde_json::from_str(source).map_err(|error| serialization(entity, error))
}

fn fingerprint<T: Serialize>(value: &T) -> Result<String, DomainStoreErrorV1> {
    let bytes = serde_json::to_vec(value).map_err(|error| serialization("fingerprint", error))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

pub(crate) async fn apply_provider_event(
    store: &crate::SqliteDomainStore,
    event: &AgentProviderEventCommitV1,
    settled: Option<dure_app::AgentHistorySettled>,
) -> Result<AgentTimelineCommitReceiptV1, DomainStoreErrorV1> {
    event.validate()?;
    let mut pending = None;
    if let Some(at) = event.mutations.iter().find_map(|mutation| match mutation {
        AgentTimelineMutationV1::SettleHistory { settled_at_ms } => Some(*settled_at_ms),
        _ => None,
    }) {
        let id = &event.interaction_session_id;
        let mut conn = store
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_agent_history_tail", error))?;
        let binding = validate_current_runtime(&mut conn, id, &event.event.runtime).await?;
        let tail = timeline_cursor_on(&mut conn, &binding).await?;
        // Only a standalone settlement has no other mutations to order with
        // the check. Synchronous callers still get the final result on return.
        let uncovered = crate::agent_history_index::uncovered(&mut conn, &binding, &tail).await?;
        drop(conn);
        if uncovered > crate::agent_history_index::BATCH_SIZE
            && event.mutations.len() == 1
            && let Some(notify) = settled
        {
            pending = Some((binding, tail, at, notify));
        } else if uncovered > 0 {
            crate::agent_history_index::prepare(store, id, &tail, false).await?;
        }
    }
    let mut connection = store
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("apply_agent_provider_event", error))?;
    let result = apply_provider_event_on(&mut connection, event, pending.is_some()).await?;
    let pending = pending
        .filter(|_| !result.duplicate)
        .map(|(binding, tail, at, notify)| {
            let check = store.history_checks.start(binding);
            (check, tail, at, notify)
        });
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("apply_agent_provider_event", error))?;
    if let Some((check, tail, at, notify)) = pending {
        tokio::spawn(verify_history(store.clone(), check, tail, at, notify));
    }
    Ok(result)
}

async fn apply_provider_event_on(
    connection: &mut SqliteConnection,
    event: &AgentProviderEventCommitV1,
    defer_history: bool,
) -> Result<AgentTimelineCommitReceiptV1, DomainStoreErrorV1> {
    let binding = validate_current_runtime(
        connection,
        &event.interaction_session_id,
        &event.event.runtime,
    )
    .await?;
    let event_fingerprint = event.source_fingerprint.clone();
    if let Some(row) = sqlx::query(
        r#"
        SELECT event_fingerprint, receipt_json
        FROM agent_timeline_source_receipts
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND provider_sequence = ?4
        "#,
    )
    .bind(event.interaction_session_id.as_str())
    .bind(&event.event.runtime.runtime_generation)
    .bind(&event.event.runtime.provider_epoch)
    .bind(event.event.sequence)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_provider_event_receipt", error))?
    {
        let stored_fingerprint: String = row
            .try_get("event_fingerprint")
            .map_err(|error| corrupt_row("agent_timeline_source_receipts", error))?;
        if stored_fingerprint != event_fingerprint {
            return Err(identity_conflict(
                "agent_provider_event",
                event.interaction_session_id.as_str(),
                "provider event identity was replayed with different normalized mutations",
            ));
        }
        let source: String = row
            .try_get("receipt_json")
            .map_err(|error| corrupt_row("agent_timeline_source_receipts", error))?;
        let mut receipt: AgentTimelineCommitReceiptV1 =
            decode("agent_provider_event_receipt", &source)?;
        receipt.duplicate = true;
        receipt.timeline_changed = false;
        receipt.pending_changed = false;
        receipt.live_text_changed = false;
        return Ok(receipt);
    }

    let provider_cursor = provider_cursor_on(
        connection,
        &event.interaction_session_id,
        &event.event.runtime,
    )
    .await?;
    if outlived_its_receipt(
        event.event.sequence,
        provider_cursor.committed_through_sequence,
    ) {
        return Ok(AgentTimelineCommitReceiptV1 {
            provider_cursor,
            timeline_cursor: timeline_cursor_on(connection, &binding).await?,
            duplicate: true,
            timeline_changed: false,
            pending_changed: false,
            live_text_changed: false,
        });
    }
    let expected_sequence = provider_cursor
        .committed_through_sequence
        .checked_add(1)
        .ok_or_else(|| storage("provider_sequence_exhausted", "provider sequence overflow"))?;
    if event.event.sequence != expected_sequence {
        return Err(identity_conflict(
            "agent_provider_event",
            event.interaction_session_id.as_str(),
            format!(
                "expected provider sequence {expected_sequence}, found {}",
                event.event.sequence
            ),
        ));
    }

    let mut exited = false;
    let mut timeline_changed = false;
    let mut pending_changed = false;
    let mut live_text_changed = false;
    for mutation in &event.mutations {
        match mutation {
            AgentTimelineMutationV1::EstablishProviderConversation {
                provider_conversation_ref,
                established_at_ms,
            } => {
                timeline_changed |= establish_provider_conversation_on(
                    connection,
                    &binding,
                    provider_conversation_ref,
                    *established_at_ms,
                )
                .await?;
            }
            AgentTimelineMutationV1::Append { item } => {
                // Reattachment reports an unanswered queue claim with the
                // lost client. Retire it in that same transaction, once.
                if item.codex_cloud_client_exit(&binding.provider_id).is_some()
                    && let Some(id) = &item.client_message_id
                    && let Some(queued) = crate::agent_queue::receipt_on(
                        connection,
                        &binding.interaction_session_id,
                        id,
                    )
                    .await?
                    && queued.state == dure_app::AgentQueuedTurnStateV1::Queued
                    && let Some(effect) =
                        turn_effect_on(connection, &binding.interaction_session_id, id).await?
                    && effect.state == AgentTurnEffectStateV1::Prepared
                {
                    crate::agent_queue::record_state_on(
                        connection,
                        &binding,
                        &queued.intent,
                        dure_app::AgentQueuedTurnStateV1::Dispatched,
                        item.created_at_ms,
                    )
                    .await?;
                }
                let appended =
                    append_provider_item_on(connection, &binding, item, event.recorded_at_ms)
                        .await?;
                timeline_changed |= appended;
                exited |= appended
                    && matches!(
                        &item.body,
                        AgentTimelineItemBodyV1::Lifecycle {
                            state: AgentTimelineLifecycleStateV1::SessionExited,
                            ..
                        }
                    );
                if appended
                    && is_terminal_turn_lifecycle(&item.body)
                    && let Some(turn_id) = &item.turn_id
                {
                    live_text_changed |= clear_turn_live_text_on(
                        connection,
                        &binding.interaction_session_id,
                        turn_id,
                    )
                    .await?;
                }
            }
            AgentTimelineMutationV1::StartSession { item } => {
                timeline_changed |= start_session_on(connection, &binding, item).await?;
            }
            AgentTimelineMutationV1::StartTurn { item } => {
                let appended = start_turn_on(connection, &binding, item).await?;
                timeline_changed |= appended;
                if appended && let Some(turn_id) = &item.turn_id {
                    live_text_changed |= clear_other_turns_live_text_on(
                        connection,
                        &binding.interaction_session_id,
                        turn_id,
                    )
                    .await?;
                }
            }
            AgentTimelineMutationV1::RecordChange { item, unsaid } => {
                timeline_changed |= record_change_on(connection, &binding, item, unsaid).await?;
            }
            AgentTimelineMutationV1::AppendText { fragment } => {
                live_text_changed |=
                    append_text_on(connection, &event.interaction_session_id, fragment).await?;
            }
            AgentTimelineMutationV1::FinishTextForProviderMessage {
                provider_message_id,
                finished_at_ms,
                recorded_answer,
            } => {
                let (timeline, live) = finish_text_on(
                    connection,
                    &binding,
                    provider_message_id,
                    *finished_at_ms,
                    recorded_answer.as_deref(),
                )
                .await?;
                timeline_changed |= timeline;
                live_text_changed |= live;
            }
            AgentTimelineMutationV1::PutPending { request } => {
                pending_changed |= put_pending_on(
                    connection,
                    &event.interaction_session_id,
                    &event.event.runtime,
                    event.event.sequence,
                    request,
                    event.recorded_at_ms,
                )
                .await?;
            }
            AgentTimelineMutationV1::ResolvePending {
                request_id,
                outcome,
                resolved_at_ms,
            } => {
                pending_changed |= settle_pending_on(
                    connection,
                    &event.interaction_session_id,
                    &event.event.runtime,
                    request_id,
                    "resolved",
                    outcome,
                    *resolved_at_ms,
                )
                .await?;
            }
            AgentTimelineMutationV1::CancelPending {
                request_id,
                reason,
                canceled_at_ms,
            } => {
                pending_changed |= settle_pending_on(
                    connection,
                    &event.interaction_session_id,
                    &event.event.runtime,
                    request_id,
                    "canceled",
                    &serde_json::json!({ "reason": reason }),
                    *canceled_at_ms,
                )
                .await?;
            }
            AgentTimelineMutationV1::SettleHistory { settled_at_ms } => {
                // The binding a view reads changes with it.
                if !defer_history {
                    // A preceding mutation may have revised the binding.
                    let current =
                        required_binding(connection, &binding.interaction_session_id).await?;
                    timeline_changed |=
                        settle_history_on(connection, &current, *settled_at_ms).await?;
                }
            }
            AgentTimelineMutationV1::AcceptInput {
                client_message_id,
                accepted_at_ms,
            } => {
                timeline_changed |= accept_input_on(
                    connection,
                    &binding,
                    event.event.sequence,
                    client_message_id,
                    *accepted_at_ms,
                )
                .await?;
            }
        }
    }

    // The provider's last event can arrive after the stop committed.
    if exited
        && crate::agent_runtime_close::effective_close_for_agent_on(connection, &binding.agent_id)
            .await?
            .is_some_and(|close| close.state == dure_app::AgentRuntimeCloseStateV1::Stopped)
    {
        crate::child_result_notices::stopped_on(connection, &binding).await?;
    }

    sqlx::query(
        r#"
        UPDATE agent_provider_streams SET committed_through_sequence = ?4
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND retired_at_ms IS NULL
        "#,
    )
    .bind(event.interaction_session_id.as_str())
    .bind(&event.event.runtime.runtime_generation)
    .bind(&event.event.runtime.provider_epoch)
    .bind(event.event.sequence)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("advance_agent_provider_cursor", error))?;
    let receipt = AgentTimelineCommitReceiptV1 {
        provider_cursor: AgentProviderCursorV1 {
            runtime: event.event.runtime.clone(),
            committed_through_sequence: event.event.sequence,
        },
        timeline_cursor: timeline_cursor_on(connection, &binding).await?,
        duplicate: false,
        timeline_changed,
        pending_changed,
        live_text_changed,
    };
    sqlx::query(
        r#"
        INSERT INTO agent_timeline_source_receipts (
            interaction_session_id, runtime_generation, provider_epoch,
            provider_sequence, event_fingerprint, receipt_json, recorded_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        "#,
    )
    .bind(event.interaction_session_id.as_str())
    .bind(&event.event.runtime.runtime_generation)
    .bind(&event.event.runtime.provider_epoch)
    .bind(event.event.sequence)
    .bind(event_fingerprint)
    .bind(encode("agent_provider_event_receipt", &receipt)?)
    .bind(event.recorded_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("write_agent_provider_event_receipt", error))?;
    Ok(receipt)
}

/// Whether the conversation holds an unconfirmed error row for `?4` written
/// after its own message row at `?3` (#4301). Bounded by the primary key
/// `(interaction_session_id, timeline_epoch, sequence)` so it never walks
/// earlier history of the conversation.
pub(crate) const HAD_UNCONFIRMED_ROW_SQL: &str = "SELECT EXISTS(\
    SELECT 1 FROM agent_timeline_rows \
    WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 \
      AND sequence > ?3 AND client_message_id = ?4 \
      AND body_type = 'error' AND json_extract(body_json, '$.code') = ?5)";

/// Settles a turn effect nobody confirmed when the provider's own events or
/// history prove that it has `client_message_id` (#4301): marks the effect
/// accepted with the host's receipt, drops any leftover client-sent mark,
/// takes back any still-waiting `<id>-queued` fallback copy, and appends a
/// `dure.delivery` / `confirmed` evidence row when an unconfirmed error row or
/// fallback copy existed so live `after` readers drop the unconfirmed line
/// immediately. A start Dure had closed as unconfirmed goes on as the running
/// turn while that closing is the newest boundary (#4817): a bridge writes
/// what its provider ended before it says that the provider has the message.
async fn accept_input_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    provider_sequence: i64,
    client_message_id: &AgentClientMessageIdV1,
    accepted_at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let session = &binding.interaction_session_id;
    let Some(effect) = turn_effect_on(connection, session, client_message_id).await? else {
        return Ok(false);
    };
    // An answer is often lost with its provider's process. The one that
    // follows reads the same conversation and speaks for that input alone.
    let known_here = effect.intent.runtime == binding.runtime
        || dure_app::agent_input_is_unanswered(effect.provider_receipt.as_ref());
    if effect.state == AgentTurnEffectStateV1::Accepted || !known_here {
        return Ok(false);
    }
    let batch_members = if effect.state == AgentTurnEffectStateV1::Prepared {
        read_prepared_meta_on(connection, session, client_message_id)
            .await?
            .1
            .map(|batch| batch.members)
            .unwrap_or_default()
    } else {
        read_settled_batch_members_on(connection, binding, &effect).await?
    };
    let receipt = serde_json::json!({
        "acceptedEventSequence": provider_sequence,
        "clientMessageId": client_message_id.as_str(),
    });
    let receipt_json = encode("agent_turn_provider_receipt", &receipt)?;
    sqlx::query(
        r#"
        UPDATE agent_turn_effects
        SET state = 'accepted',
            provider_receipt_json = ?3,
            updated_at_ms = MAX(updated_at_ms, ?4)
        WHERE interaction_session_id = ?1 AND client_message_id = ?2
        "#,
    )
    .bind(session.as_str())
    .bind(client_message_id.as_str())
    .bind(&receipt_json)
    .bind(accepted_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("accept_agent_turn_effect", error))?;
    crate::agent_sent_inputs::drop_on(connection, &effect.intent).await?;
    for member_id in &batch_members {
        sqlx::query(
            r#"
            UPDATE agent_turn_effects
            SET state = 'accepted',
                provider_receipt_json = ?3,
                updated_at_ms = MAX(updated_at_ms, ?4)
            WHERE interaction_session_id = ?1 AND client_message_id = ?2
            "#,
        )
        .bind(session.as_str())
        .bind(member_id.as_str())
        .bind(&receipt_json)
        .bind(accepted_at_ms)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("accept_agent_turn_effect", error))?;
        if let Some(member_effect) = turn_effect_on(connection, session, member_id).await? {
            crate::agent_sent_inputs::drop_on(connection, &member_effect.intent).await?;
        }
        if effect.state != AgentTurnEffectStateV1::Prepared {
            let member_took_back = crate::agent_queued_steer::take_back_fallback_on(
                connection,
                session,
                member_id,
                accepted_at_ms,
            )
            .await?;
            let member_had_unconfirmed_row: bool = sqlx::query_scalar(HAD_UNCONFIRMED_ROW_SQL)
                .bind(session.as_str())
                .bind(binding.timeline_epoch.as_str())
                .bind(effect.timeline_cursor.sequence)
                .bind(member_id.as_str())
                .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                .fetch_one(&mut *connection)
                .await
                .map_err(|error| map_sqlx("read_unconfirmed_error_row", error))?;
            if member_had_unconfirmed_row || member_took_back {
                append_item_on(
                    connection,
                    binding,
                    &AgentTimelineItemDraftV1 {
                        item_id: stable_item_id("delivery-confirmed", &(session, member_id))?,
                        turn_id: Some(effect.intent.turn_id.clone()),
                        client_message_id: Some(member_id.clone()),
                        provider_message_id: None,
                        body: AgentTimelineItemBodyV1::ProviderEvidence {
                            namespace: "dure.delivery".into(),
                            kind: "confirmed".into(),
                            value: serde_json::json!({
                                "acceptedEventSequence": provider_sequence,
                                "tookBackFallback": member_took_back,
                            }),
                        },
                        created_at_ms: accepted_at_ms,
                    },
                )
                .await?;
            }
        }
    }
    // A `prepared` effect has neither an unconfirmed line nor a `<id>-queued`
    // fallback copy, so skip both lookups on the live push-before-reply path.
    if effect.state == AgentTurnEffectStateV1::Prepared {
        return Ok(true);
    }
    let took_back = crate::agent_queued_steer::take_back_fallback_on(
        connection,
        session,
        client_message_id,
        accepted_at_ms,
    )
    .await?;
    let had_unconfirmed_row: bool = sqlx::query_scalar(HAD_UNCONFIRMED_ROW_SQL)
        .bind(session.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(effect.timeline_cursor.sequence)
        .bind(client_message_id.as_str())
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_unconfirmed_error_row", error))?;
    if had_unconfirmed_row || took_back {
        append_item_on(
            connection,
            binding,
            &AgentTimelineItemDraftV1 {
                item_id: stable_item_id("delivery-confirmed", &(session, client_message_id))?,
                turn_id: Some(effect.intent.turn_id.clone()),
                client_message_id: Some(client_message_id.clone()),
                provider_message_id: None,
                body: AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "dure.delivery".into(),
                    kind: "confirmed".into(),
                    value: serde_json::json!({
                        "acceptedEventSequence": provider_sequence,
                        "tookBackFallback": took_back,
                    }),
                },
                created_at_ms: accepted_at_ms,
            },
        )
        .await?;
    }
    if closed_unconfirmed_on(connection, binding, client_message_id).await? {
        let closing = closed_start_item_id(session, client_message_id)?;
        if latest_turn_boundary_on(connection, binding)
            .await?
            .is_some_and(|row| row.item.item_id == closing)
        {
            append_item_on(
                connection,
                binding,
                &AgentTimelineItemDraftV1 {
                    item_id: stable_item_id("turn-went-on", &(session, client_message_id))?,
                    turn_id: Some(effect.intent.turn_id.clone()),
                    client_message_id: Some(client_message_id.clone()),
                    provider_message_id: None,
                    body: AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnStarted,
                        detail: None,
                    },
                    created_at_ms: accepted_at_ms,
                },
            )
            .await?;
        }
        crate::agent_goals::go_on_after_confirmed_start_on(
            connection,
            binding,
            &closing,
            accepted_at_ms,
        )
        .await?;
    }
    Ok(true)
}

/// The row that closes the turn of a start its host refused, or one nobody
/// answered.
fn closed_start_item_id(
    session: &AgentInteractionSessionIdV1,
    client_message_id: &AgentClientMessageIdV1,
) -> Result<AgentTimelineItemIdV1, DomainStoreErrorV1> {
    stable_item_id("turn-start-rejected", &(session, client_message_id))
}

/// Whether the start ?3 closed (`closed_start_item_id`) was left unconfirmed:
/// the row before it says so under the same message (#4817). A reader that has
/// only the rows knows it by the same rule, `closesUnconfirmedStart` in
/// `src/lib/agents/chat/unconfirmedDelivery.ts`.
pub(crate) const CLOSED_UNCONFIRMED_SQL: &str = "SELECT EXISTS(\
    SELECT 1 FROM agent_timeline_rows AS closed \
    JOIN agent_timeline_rows AS said \
      ON said.interaction_session_id = closed.interaction_session_id \
      AND said.timeline_epoch = closed.timeline_epoch \
      AND said.sequence = closed.sequence - 1 \
      AND said.client_message_id = closed.client_message_id \
    WHERE closed.interaction_session_id = ?1 AND closed.timeline_epoch = ?2 \
      AND closed.item_id = ?3 \
      AND said.body_type = 'error' AND json_extract(said.body_json, '$.code') = ?4)";

async fn closed_unconfirmed_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    client_message_id: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    let session = &binding.interaction_session_id;
    sqlx::query_scalar(CLOSED_UNCONFIRMED_SQL)
        .bind(session.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(closed_start_item_id(session, client_message_id)?.as_str())
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_unconfirmed_start", error))
}

/// Whether `row` closed the turn of a start that was left unconfirmed and
/// whose provider has its message after all: that turn did not fail there.
pub(crate) async fn went_on_after_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    row: &AgentTimelineRowV1,
) -> Result<bool, DomainStoreErrorV1> {
    let session = &binding.interaction_session_id;
    let Some(id) = &row.item.client_message_id else {
        return Ok(false);
    };
    if row.item.item_id != closed_start_item_id(session, id)? {
        return Ok(false);
    }
    Ok(
        crate::remote_message_notices::confirmed_input_on(connection, session, id).await?
            && closed_unconfirmed_on(connection, binding, id).await?,
    )
}

fn is_provider_event_acceptance(receipt: Option<&serde_json::Value>) -> bool {
    receipt.is_some_and(|value| value.get("acceptedEventSequence").is_some())
}

async fn establish_provider_conversation_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    provider_conversation_ref: &str,
    established_at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    match binding.provider_conversation_ref.as_deref() {
        Some(current) if current == provider_conversation_ref => return Ok(false),
        Some(_) => {
            return Err(identity_conflict(
                "agent_provider_conversation",
                binding.interaction_session_id.as_str(),
                "provider conversation reference conflicts with the current binding",
            ));
        }
        None => {}
    }
    let next_revision = binding
        .binding_revision
        .checked_add(1)
        .ok_or_else(|| storage("binding_revision_exhausted", "binding revision overflow"))?;
    let updated = sqlx::query(
        r#"
        UPDATE agent_interaction_sessions SET
            provider_conversation_ref = ?2,
            binding_revision = ?3,
            updated_at_ms = MAX(updated_at_ms, ?4)
        WHERE interaction_session_id = ?1
          AND binding_revision = ?5
          AND provider_conversation_ref IS NULL
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(provider_conversation_ref)
    .bind(next_revision)
    .bind(established_at_ms)
    .bind(binding.binding_revision)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("establish_agent_provider_conversation", error))?;
    if updated.rows_affected() != 1 {
        return Err(identity_conflict(
            "agent_provider_conversation",
            binding.interaction_session_id.as_str(),
            "provider conversation binding changed concurrently",
        ));
    }
    Ok(true)
}

pub(crate) async fn record_provider_gap(
    pool: &SqlitePool,
    gap: &AgentProviderGapV1,
) -> Result<AgentTimelineCommitReceiptV1, DomainStoreErrorV1> {
    gap.validate()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("record_agent_provider_gap", error))?;
    let result = record_provider_gap_on(&mut connection, gap).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("record_agent_provider_gap", error))?;
    Ok(result)
}

pub(crate) async fn backfill_assistant_message(
    pool: &SqlitePool,
    interaction_session_id: &AgentInteractionSessionIdV1,
    timeline_epoch: &AgentTimelineEpochV1,
    item_id: &AgentTimelineItemIdV1,
    markdown: &str,
) -> Result<Option<AgentTimelineCursorV1>, DomainStoreErrorV1> {
    let replacement = AgentTimelineItemBodyV1::Message {
        role: AgentTimelineMessageRoleV1::Assistant,
        markdown: markdown.to_owned(),
    };
    replacement.validate()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("backfill_agent_timeline_assistant_message", error))?;
    let Some(binding) = binding_on(&mut connection, interaction_session_id).await? else {
        return Ok(None);
    };
    if binding.timeline_epoch != *timeline_epoch {
        return Ok(None);
    }
    let Some(source) = sqlx::query_scalar::<_, String>(
        r#"
        SELECT body_json FROM agent_timeline_rows
        WHERE interaction_session_id = ?1
          AND timeline_epoch = ?2
          AND item_id = ?3
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(timeline_epoch.as_str())
    .bind(item_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("backfill_agent_timeline_assistant_message", error))?
    else {
        return Ok(None);
    };
    let existing: AgentTimelineItemBodyV1 = decode("agent_timeline_rows.body_json", &source)?;
    match existing {
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            markdown: current,
        } if current != markdown => {}
        _ => return Ok(None),
    }
    sqlx::query(
        r#"
        UPDATE agent_timeline_rows
        SET body_json = ?4
        WHERE interaction_session_id = ?1
          AND timeline_epoch = ?2
          AND item_id = ?3
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(timeline_epoch.as_str())
    .bind(item_id.as_str())
    .bind(encode("agent_timeline_item", &replacement)?)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("backfill_agent_timeline_assistant_message", error))?;
    let cursor = timeline_cursor_on(&mut connection, &binding).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("backfill_agent_timeline_assistant_message", error))?;
    Ok(Some(cursor))
}

pub(crate) async fn reconcile_history(
    pool: &SqlitePool,
    snapshot: &AgentHistorySnapshotV1,
) -> Result<AgentHistorySnapshotReceiptV1, DomainStoreErrorV1> {
    snapshot.validate_seed()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("reconcile_agent_history", error))?;
    let result = reconcile_history_on(&mut connection, snapshot).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("reconcile_agent_history", error))?;
    Ok(result)
}

pub(crate) async fn history_hydration_authority(
    pool: &SqlitePool,
    interaction_session_id: &AgentInteractionSessionIdV1,
) -> Result<AgentHistoryHydrationAuthorityV1, DomainStoreErrorV1> {
    let mut connection = pool
        .begin()
        .await
        .map_err(|error| map_sqlx("agent_history_hydration_authority", error))?;
    let result = history_hydration_authority_on(&mut connection, interaction_session_id).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("agent_history_hydration_authority", error))?;
    Ok(result)
}

pub(crate) async fn history_hydration_authority_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
) -> Result<AgentHistoryHydrationAuthorityV1, DomainStoreErrorV1> {
    let binding = required_binding(connection, interaction_session_id).await?;
    let disposition = if binding.provider_conversation_ref.is_none() {
        if binding.history_complete {
            AgentHistoryHydrationDispositionV1::Complete
        } else if has_history_boundary(connection, &binding).await? {
            AgentHistoryHydrationDispositionV1::KnownGap
        } else {
            return Err(identity_conflict(
                "agent_history_hydration",
                interaction_session_id.as_str(),
                "an incomplete timeline has no provider conversation authority",
            ));
        }
    } else if has_canonical_history_content(connection, &binding).await? {
        // A boundary is itself canonical content. Older history is never
        // inserted ahead of what the timeline holds, but another runtime
        // may have continued the conversation since.
        AgentHistoryHydrationDispositionV1::Continuable
    } else if binding.history_complete {
        AgentHistoryHydrationDispositionV1::Complete
    } else {
        AgentHistoryHydrationDispositionV1::Seedable
    };
    let newest_provider_message_id =
        if disposition == AgentHistoryHydrationDispositionV1::Continuable {
            newest_provider_message_id(connection, &binding).await?
        } else {
            None
        };
    Ok(AgentHistoryHydrationAuthorityV1 {
        binding,
        disposition,
        newest_provider_message_id,
    })
}

async fn reconcile_history_on(
    connection: &mut SqliteConnection,
    snapshot: &AgentHistorySnapshotV1,
) -> Result<AgentHistorySnapshotReceiptV1, DomainStoreErrorV1> {
    let current = required_binding(connection, &snapshot.binding.interaction_session_id).await?;
    if !current.same_history_authority(&snapshot.binding) {
        return Err(identity_conflict(
            "agent_history_snapshot",
            snapshot.binding.interaction_session_id.as_str(),
            "snapshot binding does not match the current interaction authority",
        ));
    }
    // A complete history, or a known gap such as an earlier window's boundary,
    // is never seeded again.
    if current.history_complete || has_history_boundary(connection, &current).await? {
        return Ok(AgentHistorySnapshotReceiptV1 {
            timeline_cursor: timeline_cursor_on(connection, &current).await?,
            binding: current,
            newly_completed: false,
            timeline_changed: false,
        });
    }
    if current != snapshot.binding {
        return Err(identity_conflict(
            "agent_history_snapshot",
            snapshot.binding.interaction_session_id.as_str(),
            "incomplete binding changed after the history snapshot was acquired",
        ));
    }
    if has_canonical_history_content(connection, &current).await? {
        return Err(identity_conflict(
            "agent_history_snapshot",
            snapshot.binding.interaction_session_id.as_str(),
            "an incomplete timeline already contains canonical conversation content",
        ));
    }

    let notices = crate::child_result_notices::resolve_history_notices_on(
        connection,
        &current,
        &snapshot.items,
    )
    .await?;
    let mut timeline_changed = false;
    for item in &snapshot.items {
        let item = crate::child_result_notices::apply_recorded_notice(item, &notices);
        timeline_changed |= append_item_on(connection, &current, &item).await?;
    }
    if snapshot.omits_older_history() {
        // The newest window is shown behind its boundary; the history stays
        // incomplete, a known gap that is never seeded again.
        return Ok(AgentHistorySnapshotReceiptV1 {
            timeline_cursor: timeline_cursor_on(connection, &current).await?,
            binding: current,
            newly_completed: false,
            timeline_changed,
        });
    }
    let updated = sqlx::query(
        r#"
        UPDATE agent_interaction_sessions
        SET history_complete = 1, updated_at_ms = MAX(updated_at_ms, ?2)
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?3
          AND provider_epoch = ?4
          AND binding_revision = ?5
          AND history_complete = 0
        "#,
    )
    .bind(current.interaction_session_id.as_str())
    .bind(snapshot.observed_at_ms)
    .bind(&current.runtime.runtime_generation)
    .bind(&current.runtime.provider_epoch)
    .bind(current.binding_revision)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("reconcile_agent_history", error))?;
    if updated.rows_affected() != 1 {
        return Err(identity_conflict(
            "agent_history_snapshot",
            current.interaction_session_id.as_str(),
            "history authority changed before the snapshot committed",
        ));
    }
    let completed = required_binding(connection, &current.interaction_session_id).await?;
    Ok(AgentHistorySnapshotReceiptV1 {
        timeline_cursor: timeline_cursor_on(connection, &completed).await?,
        binding: completed,
        newly_completed: true,
        timeline_changed,
    })
}

pub(crate) async fn continue_history(
    pool: &SqlitePool,
    snapshot: &AgentHistorySnapshotV1,
) -> Result<AgentHistorySnapshotReceiptV1, DomainStoreErrorV1> {
    snapshot.validate()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("continue_agent_history", error))?;
    let result = continue_history_on(&mut connection, snapshot).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("continue_agent_history", error))?;
    Ok(result)
}

/// Continues a timeline that already holds part of the provider conversation
/// with what the provider recorded after it, for example in a Terminal between
/// two Chat sessions. The newest snapshot item whose provider message the
/// timeline holds is where the two meet, and only what follows it is
/// appended, each item once. A snapshot that reaches no held provider message
/// but opens at a window or a compaction starts after everything the timeline
/// holds: it follows the held rows behind a boundary that marks the provider
/// history between them. The boundary is placed in the transcript when the
/// snapshot opens at a place there and says where the records of the newest
/// provider message the timeline holds end. Any other snapshot cannot be
/// placed after the held rows, and older history is never inserted ahead of
/// them, so nothing is appended. Neither is anything while a turn is in
/// flight.
async fn continue_history_on(
    connection: &mut SqliteConnection,
    snapshot: &AgentHistorySnapshotV1,
) -> Result<AgentHistorySnapshotReceiptV1, DomainStoreErrorV1> {
    let current = required_binding(connection, &snapshot.binding.interaction_session_id).await?;
    if !current.same_history_authority(&snapshot.binding) {
        return Err(identity_conflict(
            "agent_history_snapshot",
            snapshot.binding.interaction_session_id.as_str(),
            "snapshot binding does not match the current interaction authority",
        ));
    }
    let history = snapshot.history_items();
    let continued = if timeline_in_flight(connection, &current).await? {
        None
    } else if let Some(meeting) = newest_held_history_item(connection, &current, history).await? {
        Some((false, &history[meeting + 1..]))
    } else if snapshot.opening_boundary().is_some()
        && holds_provider_messages(connection, &current).await?
    {
        Some((true, history))
    } else {
        None
    };
    let mut timeline_changed = false;
    if let Some((behind_gap, continued)) = continued.filter(|(_, items)| !items.is_empty()) {
        if behind_gap {
            let range = held_history_gap_range(connection, &current, snapshot).await?;
            timeline_changed |= append_item_on(
                connection,
                &current,
                &history_gap(&current, &continued[0], range)?,
            )
            .await?;
        }
        let notices = crate::child_result_notices::resolve_history_notices_on(
            connection, &current, continued,
        )
        .await?;
        for item in continued {
            if !has_timeline_item(connection, &current, &item.item_id).await? {
                let item = crate::child_result_notices::apply_recorded_notice(item, &notices);
                timeline_changed |= append_item_on(connection, &current, &item).await?;
            }
        }
        // A window leaves out history the provider resumes from; the summary
        // a compaction opens with stands in for the records before it.
        if behind_gap && snapshot.omits_older_history() && current.history_complete {
            set_history_complete_on(
                connection,
                &current.interaction_session_id,
                false,
                snapshot.observed_at_ms,
            )
            .await?;
        }
    }
    let binding = required_binding(connection, &current.interaction_session_id).await?;
    Ok(AgentHistorySnapshotReceiptV1 {
        timeline_cursor: timeline_cursor_on(connection, &binding).await?,
        binding,
        newly_completed: false,
        timeline_changed,
    })
}

/// The boundary a continued timeline shows where it skips provider history,
/// before the first item it continues with: placed at `range` in the
/// transcript, a view pages the history between the held rows and the
/// continued ones into it; without one, at no place a reader could page.
fn history_gap(
    binding: &AgentInteractionBindingV1,
    first: &AgentTimelineItemDraftV1,
    range: Option<(i64, i64)>,
) -> Result<AgentTimelineItemDraftV1, DomainStoreErrorV1> {
    Ok(AgentTimelineItemDraftV1 {
        item_id: stable_item_id(
            "history-gap",
            &(
                binding.interaction_session_id.clone(),
                first.item_id.clone(),
            ),
        )?,
        turn_id: None,
        client_message_id: None,
        provider_message_id: None,
        body: AgentTimelineItemBodyV1::history_gap(range),
        created_at_ms: first.created_at_ms,
    })
}

/// Where the provider history a continued timeline skips lies in the
/// transcript: from where the records of the newest provider message the
/// timeline holds end, as the snapshot found them, to where the snapshot's
/// history starts. A measurement of any other message describes rows this
/// timeline no longer ends with.
async fn held_history_gap_range(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    snapshot: &AgentHistorySnapshotV1,
) -> Result<Option<(i64, i64)>, DomainStoreErrorV1> {
    let (Some(held), Some(resumed_at)) = (
        snapshot.held_history_end.as_ref(),
        snapshot
            .opening_boundary()
            .and_then(|boundary| boundary.body.transcript_history_start()),
    ) else {
        return Ok(None);
    };
    let newest = newest_provider_message_id(connection, binding).await?;
    Ok((newest.as_ref() == Some(&held.provider_message_id))
        .then_some((held.transcript_offset, resumed_at)))
}

/// The provider message of the newest timeline row that names one.
async fn newest_provider_message_id(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<AgentProviderMessageIdV1>, DomainStoreErrorV1> {
    let newest = sqlx::query_scalar::<_, String>(
        r#"
        SELECT provider_message_id FROM agent_timeline_rows
        WHERE interaction_session_id = ?1
          AND timeline_epoch = ?2
          AND provider_message_id IS NOT NULL
        ORDER BY sequence DESC LIMIT 1
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("agent_history_newest_provider_message", error))?;
    parse_optional_id(
        "agent_timeline_rows.provider_message_id",
        newest,
        AgentProviderMessageIdV1::new,
    )
}

/// The index of the newest history item whose provider message the timeline
/// holds, from a live row or an earlier history.
async fn newest_held_history_item(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    history: &[AgentTimelineItemDraftV1],
) -> Result<Option<usize>, DomainStoreErrorV1> {
    let candidates = history
        .iter()
        .filter_map(|item| item.provider_message_id.as_ref())
        .map(AgentProviderMessageIdV1::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    if candidates.is_empty() {
        return Ok(None);
    }
    let held = sqlx::query_scalar::<_, String>(
        r#"
        SELECT DISTINCT provider_message_id FROM agent_timeline_rows
        WHERE interaction_session_id = ?1
          AND timeline_epoch = ?2
          AND provider_message_id IN (SELECT value FROM json_each(?3))
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(encode("agent_history_provider_messages", &candidates)?)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("continue_agent_history", error))?
    .into_iter()
    .collect::<std::collections::BTreeSet<_>>();
    Ok(history.iter().rposition(|item| {
        item.provider_message_id
            .as_ref()
            .is_some_and(|id| held.contains(id.as_str()))
    }))
}

async fn holds_provider_messages(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, i64>(
        r#"
        SELECT EXISTS (
            SELECT 1 FROM agent_timeline_rows
            WHERE interaction_session_id = ?1
              AND timeline_epoch = ?2
              AND provider_message_id IS NOT NULL
        )
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .fetch_one(&mut *connection)
    .await
    .map(|found| found > 0)
    .map_err(|error| map_sqlx("continue_agent_history", error))
}

pub(crate) async fn has_timeline_item(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    item_id: &AgentTimelineItemIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, i64>(
        r#"
        SELECT EXISTS (
            SELECT 1 FROM agent_timeline_rows
            WHERE interaction_session_id = ?1 AND item_id = ?2
        )
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(item_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map(|found| found > 0)
    .map_err(|error| map_sqlx("read_agent_timeline_item", error))
}

/// A running turn, an open request or streaming text owns the timeline's tail.
async fn timeline_in_flight(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, DomainStoreErrorV1> {
    if active_turn_for_session(connection, binding)
        .await?
        .is_some()
        || !pending_for_runtime(
            connection,
            &binding.interaction_session_id,
            &binding.runtime,
        )
        .await?
        .is_empty()
    {
        return Ok(true);
    }
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM agent_timeline_live_text WHERE interaction_session_id = ?1",
    )
    .bind(binding.interaction_session_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map(|count| count > 0)
    .map_err(|error| map_sqlx("continue_agent_history", error))
}

async fn has_canonical_history_content(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, DomainStoreErrorV1> {
    let canonical_content = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT EXISTS (
            SELECT 1 FROM agent_timeline_rows
            WHERE interaction_session_id = ?1
              AND timeline_epoch = ?2
              AND CASE
                    WHEN json_valid(body_json) = 0 THEN 1
                    WHEN json_extract(body_json, '$.type') = 'provider_evidence' THEN 0
                    WHEN json_extract(body_json, '$.type') = 'lifecycle'
                         AND json_extract(body_json, '$.state') IN (
                             'session_ready', 'turn_started', 'turn_completed', 'turn_canceled'
                         )
                         AND json_extract(body_json, '$.detail') IS NULL
                        THEN 0
                    WHEN json_extract(body_json, '$.type') = 'lifecycle'
                         AND json_extract(body_json, '$.state') = 'session_exited'
                         AND (
                             json_extract(body_json, '$.detail') IS NULL
                             OR CASE
                                    WHEN json_valid(
                                        json_extract(body_json, '$.detail')
                                    ) = 1
                                    THEN json_type(
                                             json_extract(body_json, '$.detail')
                                         ) = 'object'
                                         AND (
                                             SELECT COUNT(*) FROM json_each(
                                                 json_extract(body_json, '$.detail')
                                             )
                                         ) = 2
                                         AND json_type(
                                             json_extract(body_json, '$.detail'), '$.code'
                                         ) = 'integer'
                                         AND json_extract(
                                             json_extract(body_json, '$.detail'), '$.code'
                                         ) = 0
                                         AND json_type(
                                             json_extract(body_json, '$.detail'), '$.signal'
                                         ) = 'null'
                                    ELSE 0
                                END
                         )
                        THEN 0
                    ELSE 1
                  END = 1
            LIMIT 1
        )
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("reconcile_agent_history", error))?;
    if canonical_content > 0 {
        return Ok(true);
    }

    let pending = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*) FROM agent_pending_requests
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND state = 'pending'
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(&binding.runtime.runtime_generation)
    .bind(&binding.runtime.provider_epoch)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("reconcile_agent_history", error))?;
    if pending > 0 {
        return Ok(true);
    }
    let live_text = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM agent_timeline_live_text WHERE interaction_session_id = ?1",
    )
    .bind(binding.interaction_session_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("reconcile_agent_history", error))?;
    Ok(live_text > 0)
}

async fn has_history_boundary(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query(crate::agent_history_index::BOUNDARIES)
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map(|row| row.is_some())
        .map_err(|error| map_sqlx("agent_history_hydration_authority", error))
}

async fn verify_history(
    store: crate::SqliteDomainStore,
    check: std::sync::Arc<AgentInteractionBindingV1>,
    tail: AgentTimelineCursorV1,
    at: i64,
    notify: dure_app::AgentHistorySettled,
) {
    let mut delay = std::time::Duration::from_secs(1);
    loop {
        match finish_history(&store, &check, &tail, at).await {
            Ok(Some(cursor)) => {
                // Clear the gate before publishing, even for an unchanged result.
                drop(check);
                notify(cursor);
                return;
            }
            Ok(None) => return,
            Err(_) if store.pool.is_closed() => return,
            Err(_) => {
                log::warn!("Could not verify Chat history, retrying in {delay:?}");
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(std::time::Duration::from_secs(60));
            }
        }
    }
}

/// Only the runtime that reconciled this history may finish its check.
/// A crash leaves the last verified result and a resumable indexed prefix.
async fn finish_history(
    store: &crate::SqliteDomainStore,
    owner: &AgentInteractionBindingV1,
    tail: &AgentTimelineCursorV1,
    at: i64,
) -> Result<Option<AgentTimelineCursorV1>, DomainStoreErrorV1> {
    let id = &owner.interaction_session_id;
    if !binding(&store.pool, id)
        .await?
        .is_some_and(|b| owner.same_runtime_authority(&b))
    {
        return Ok(None);
    }
    crate::agent_history_index::prepare(store, id, tail, true).await?;
    let mut tx = store
        .begin_immediate_with_retry("finish_agent_history")
        .await?;
    let Some(current) = binding_on(&mut tx, id).await? else {
        return Ok(None);
    };
    // The first input may establish the provider conversation while we read.
    // Its runtime still owns this timeline, but a replacement never does.
    if !owner.same_runtime_authority(&current) {
        return Ok(None);
    }
    settle_history_on(&mut tx, &current, at).await?;
    let cursor = timeline_cursor_on(&mut tx, &current).await?;
    tx.commit()
        .await
        .map_err(|error| map_sqlx("finish_agent_history", error))?;
    Ok(Some(cursor))
}

/// Settles the history a runtime reconciled through its own events: complete
/// unless a row marks provider history the timeline leaves out, such as the
/// boundary of a window, of a message too large to read or of a replay gap.
/// Derived from the rows alone, it also settles a binding whose history an
/// earlier attach reconciled.
async fn settle_history_on(
    connection: &mut SqliteConnection,
    current: &AgentInteractionBindingV1,
    settled_at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let complete = !omits_provider_history(connection, current).await?;
    if current.history_complete == complete {
        return Ok(false);
    }
    set_history_complete_on(
        connection,
        &current.interaction_session_id,
        complete,
        settled_at_ms,
    )
    .await?;
    Ok(true)
}

async fn omits_provider_history(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, DomainStoreErrorV1> {
    let boundaries = sqlx::query_scalar::<_, String>(crate::agent_history_index::BOUNDARIES)
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| map_sqlx("settle_agent_history", error))?;
    for source in boundaries {
        let Ok(body) = decode::<AgentTimelineItemBodyV1>("agent_timeline_rows.body_json", &source)
        else {
            // An unreadable boundary cannot prove completeness. Retrying
            // the same immutable row cannot recover the missing history.
            log::warn!("Unreadable Chat history boundary, keeping history incomplete");
            return Ok(true);
        };
        if body.omits_provider_history() {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn set_history_complete_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    complete: bool,
    observed_at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        r#"
        UPDATE agent_interaction_sessions
        SET history_complete = ?3, updated_at_ms = MAX(updated_at_ms, ?2)
        WHERE interaction_session_id = ?1
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(observed_at_ms)
    .bind(complete)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("set_agent_history_complete", error))?;
    Ok(())
}

// A provider's explicit omission is already proof of a gap. Persist it
// with its row, even if the backend stops before the full check finishes.
async fn append_provider_item_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    item: &AgentTimelineItemDraftV1,
    at: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let appended = append_item_on(connection, binding, item).await?;
    if item.body.omits_provider_history() {
        set_history_complete_on(connection, &binding.interaction_session_id, false, at).await?;
        return Ok(appended || binding.history_complete);
    }
    Ok(appended)
}

async fn record_provider_gap_on(
    connection: &mut SqliteConnection,
    gap: &AgentProviderGapV1,
) -> Result<AgentTimelineCommitReceiptV1, DomainStoreErrorV1> {
    let binding =
        validate_current_runtime(connection, &gap.interaction_session_id, &gap.runtime).await?;
    if let Some(source) = sqlx::query_scalar::<_, String>(
        r#"
        SELECT receipt_json FROM agent_provider_gaps
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND requested_after_sequence = ?4
          AND dropped_through_sequence = ?5
        "#,
    )
    .bind(gap.interaction_session_id.as_str())
    .bind(&gap.runtime.runtime_generation)
    .bind(&gap.runtime.provider_epoch)
    .bind(gap.requested_after_sequence)
    .bind(gap.dropped_through_sequence)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_provider_gap", error))?
    {
        let mut receipt: AgentTimelineCommitReceiptV1 =
            decode("agent_provider_gap_receipt", &source)?;
        receipt.duplicate = true;
        receipt.timeline_changed = false;
        receipt.pending_changed = false;
        receipt.live_text_changed = false;
        return Ok(receipt);
    }
    let current = provider_cursor_on(connection, &gap.interaction_session_id, &gap.runtime).await?;
    if current.committed_through_sequence != gap.requested_after_sequence {
        return Err(identity_conflict(
            "agent_provider_gap",
            gap.interaction_session_id.as_str(),
            format!(
                "gap starts after {}, but the durable provider cursor is {}",
                gap.requested_after_sequence, current.committed_through_sequence
            ),
        ));
    }
    let item = AgentTimelineItemDraftV1 {
        item_id: stable_item_id("gap", gap)?,
        turn_id: None,
        client_message_id: None,
        provider_message_id: None,
        body: AgentTimelineItemBodyV1::HistoryBoundary {
            reason: "provider_replay_gap".into(),
            requested_after_provider_sequence: gap.requested_after_sequence,
            dropped_through_provider_sequence: gap.dropped_through_sequence,
        },
        created_at_ms: gap.observed_at_ms,
    };
    let timeline_changed =
        append_provider_item_on(connection, &binding, &item, gap.observed_at_ms).await?;
    sqlx::query(
        r#"
        UPDATE agent_provider_streams SET committed_through_sequence = ?4
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND retired_at_ms IS NULL
        "#,
    )
    .bind(gap.interaction_session_id.as_str())
    .bind(&gap.runtime.runtime_generation)
    .bind(&gap.runtime.provider_epoch)
    .bind(gap.dropped_through_sequence)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("record_agent_provider_gap", error))?;
    let receipt = AgentTimelineCommitReceiptV1 {
        provider_cursor: AgentProviderCursorV1 {
            runtime: gap.runtime.clone(),
            committed_through_sequence: gap.dropped_through_sequence,
        },
        timeline_cursor: timeline_cursor_on(connection, &binding).await?,
        duplicate: false,
        timeline_changed,
        pending_changed: false,
        live_text_changed: false,
    };
    sqlx::query(
        r#"
        INSERT INTO agent_provider_gaps (
            interaction_session_id, runtime_generation, provider_epoch,
            requested_after_sequence, dropped_through_sequence, receipt_json, observed_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        "#,
    )
    .bind(gap.interaction_session_id.as_str())
    .bind(&gap.runtime.runtime_generation)
    .bind(&gap.runtime.provider_epoch)
    .bind(gap.requested_after_sequence)
    .bind(gap.dropped_through_sequence)
    .bind(encode("agent_provider_gap_receipt", &receipt)?)
    .bind(gap.observed_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("record_agent_provider_gap", error))?;
    Ok(receipt)
}

// Reattachment holds the writer here. Walk lifecycle events in reverse, so
// the cost of finding the last session does not include the conversation text.
pub(crate) const SESSION_BOUNDARY_SQL: &str = r#"
    SELECT lifecycle_state
    FROM agent_timeline_rows INDEXED BY agent_timeline_rows_lifecycle_sequence
    WHERE interaction_session_id = ?1 AND timeline_epoch = ?2
      AND body_type = 'lifecycle'
      AND (lifecycle_state IN ('session_ready', 'session_failed', 'session_exited')
           OR (lifecycle_state = 'turn_failed'
               AND json_extract(body_json, '$.detail') = 'runtime_replaced'))
    ORDER BY sequence DESC
    LIMIT 1
"#;

/// Appends a session start unless the current timeline already reads as
/// running: its newest session lifecycle row is `session_ready`, and no
/// runtime replacement closed a turn after it. Such a replacement ended the
/// old session whether or not its exit was recorded, so its replacement's
/// start is written after it. A start whose row the timeline already holds
/// is a replay of the launch that wrote it, and adds nothing whatever time
/// it carries. The active-turn read and the clients' projections read only
/// the session rows; no turn starts between that replacement and its start,
/// since a turn needs the registered runtime.
async fn start_session_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    item: &AgentTimelineItemDraftV1,
) -> Result<bool, DomainStoreErrorV1> {
    let newest: Option<String> = sqlx::query_scalar(SESSION_BOUNDARY_SQL)
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_session_lifecycle", error))?;
    if newest.as_deref() == Some("session_ready")
        || has_timeline_item(connection, binding, &item.item_id).await?
    {
        return Ok(false);
    }
    append_item_on(connection, binding, item).await
}

/// Starts a turn the provider began by itself unless a turn is active
/// ([`AgentTimelineMutationV1::StartTurn`]). The check and the row share the
/// write transaction with every prompt's admission, so of a prompt's turn
/// and the provider's, whichever the store saw first is the running turn.
async fn start_turn_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    item: &AgentTimelineItemDraftV1,
) -> Result<bool, DomainStoreErrorV1> {
    if active_turn_for_session(connection, binding)
        .await?
        .is_some()
    {
        return Ok(false);
    }
    append_item_on(connection, binding, item).await
}

/// Appends provider evidence unless the newest of its namespace and kind on
/// the current timeline, or `unsaid` where there is none, says the same.
async fn record_change_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    item: &AgentTimelineItemDraftV1,
    unsaid: &serde_json::Value,
) -> Result<bool, DomainStoreErrorV1> {
    let AgentTimelineItemBodyV1::ProviderEvidence {
        namespace,
        kind,
        value,
    } = &item.body
    else {
        return append_item_on(connection, binding, item).await;
    };
    let newest: Option<String> = sqlx::query_scalar(
        r#"
        SELECT json_extract(body_json, '$.value')
        FROM agent_timeline_rows
        WHERE interaction_session_id = ?1
          AND timeline_epoch = ?2
          AND json_valid(body_json) = 1
          AND json_extract(body_json, '$.type') = 'provider_evidence'
          AND json_extract(body_json, '$.namespace') = ?3
          AND json_extract(body_json, '$.kind') = ?4
        ORDER BY sequence DESC
        LIMIT 1
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(namespace)
    .bind(kind)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_timeline_evidence", error))?;
    let said = newest.and_then(|newest| serde_json::from_str(&newest).ok());
    if said.as_ref().unwrap_or(unsaid) == value {
        return Ok(false);
    }
    append_item_on(connection, binding, item).await
}

pub(crate) async fn append_item_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    item: &AgentTimelineItemDraftV1,
) -> Result<bool, DomainStoreErrorV1> {
    item.validate()?;
    if let AgentTimelineItemBodyV1::Notice { notice, .. } = &item.body {
        notice.validate_written()?;
    }
    if let Some(row) = sqlx::query(
        r#"
        SELECT timeline_epoch, sequence, item_id, turn_id, client_message_id,
               provider_message_id, body_json, created_at_ms
        FROM agent_timeline_rows
        WHERE interaction_session_id = ?1 AND item_id = ?2
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(item.item_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_timeline_item", error))?
    {
        let existing = timeline_row_from_row(row)?;
        if is_same_item(&existing.item, item) && existing.cursor.epoch == binding.timeline_epoch {
            return Ok(false);
        }
        return Err(identity_conflict(
            "agent_timeline_item",
            item.item_id.as_str(),
            "stable item ID was replayed with different content",
        ));
    }
    let sequence = latest_timeline_sequence(connection, binding)
        .await?
        .checked_add(1)
        .ok_or_else(|| storage("timeline_sequence_exhausted", "timeline sequence overflow"))?;
    sqlx::query(
        r#"
        INSERT INTO agent_timeline_rows (
            interaction_session_id, timeline_epoch, sequence, item_id, turn_id,
            client_message_id, provider_message_id, body_json, created_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(sequence)
    .bind(item.item_id.as_str())
    .bind(item.turn_id.as_ref().map(AgentTurnIdV1::as_str))
    .bind(
        item.client_message_id
            .as_ref()
            .map(AgentClientMessageIdV1::as_str),
    )
    .bind(
        item.provider_message_id
            .as_ref()
            .map(AgentProviderMessageIdV1::as_str),
    )
    .bind(encode("agent_timeline_item", &item.body)?)
    .bind(item.created_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("append_agent_timeline_item", error))?;
    clear_running_copy_on(connection, binding, &item.body, sequence).await?;
    Ok(true)
}

async fn append_text_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    fragment: &AgentTimelineTextFragmentV1,
) -> Result<bool, DomainStoreErrorV1> {
    fragment.validate()?;
    let existing = sqlx::query(
        r#"
        SELECT stream_id, item_id, kind, text_value, turn_id, client_message_id,
               provider_message_id, updated_at_ms
        FROM agent_timeline_live_text
        WHERE interaction_session_id = ?1 AND stream_id = ?2
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(fragment.stream_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_timeline_live_text", error))?;
    if let Some(row) = existing {
        let current = live_text_from_row(row)?;
        if current.item_id != fragment.item_id
            || current.kind != fragment.kind
            || current.turn_id != fragment.turn_id
            || current.client_message_id != fragment.client_message_id
            || current.provider_message_id != fragment.provider_message_id
        {
            return Err(identity_conflict(
                "agent_timeline_text_stream",
                fragment.stream_id.as_str(),
                "text stream metadata changed after the first fragment",
            ));
        }
        if fragment.fragment.is_empty() {
            return Ok(false);
        }
        let next_len = current
            .text
            .len()
            .checked_add(fragment.fragment.len())
            .ok_or_else(|| storage("timeline_text_exhausted", "live text length overflow"))?;
        if next_len > MAX_AGENT_TIMELINE_TEXT_BYTES_V1 {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "textFragment.fragment",
                reason: "cumulative live text exceeds the bounded text size".into(),
            });
        }
        sqlx::query(
            r#"
            UPDATE agent_timeline_live_text
            SET text_value = text_value || ?3, updated_at_ms = MAX(updated_at_ms, ?4)
            WHERE interaction_session_id = ?1 AND stream_id = ?2
            "#,
        )
        .bind(interaction_session_id.as_str())
        .bind(fragment.stream_id.as_str())
        .bind(&fragment.fragment)
        .bind(fragment.observed_at_ms)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("append_agent_timeline_live_text", error))?;
        return Ok(true);
    }
    let live_head_count = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*) FROM agent_timeline_live_text
        WHERE interaction_session_id = ?1
        "#,
    )
    .bind(interaction_session_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("append_agent_timeline_live_text", error))?;
    if live_head_count
        >= i64::try_from(MAX_AGENT_TIMELINE_LIVE_TEXT_HEADS_V1)
            .map_err(|_| storage("timeline_live_text_limit", "live-head limit is outside i64"))?
    {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "textFragment.streamId",
            reason: "exceeds the per-interaction live text head limit".into(),
        });
    }
    sqlx::query(
        r#"
        INSERT INTO agent_timeline_live_text (
            interaction_session_id, stream_id, item_id, kind, text_value, turn_id,
            client_message_id, provider_message_id, updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(fragment.stream_id.as_str())
    .bind(fragment.item_id.as_str())
    .bind(text_kind(&fragment.kind))
    .bind(&fragment.fragment)
    .bind(fragment.turn_id.as_ref().map(AgentTurnIdV1::as_str))
    .bind(
        fragment
            .client_message_id
            .as_ref()
            .map(AgentClientMessageIdV1::as_str),
    )
    .bind(fragment.provider_message_id.as_str())
    .bind(fragment.observed_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("append_agent_timeline_live_text", error))?;
    Ok(true)
}

/// The row a streamed text becomes once it is finished.
fn finished_text(live: AgentTimelineLiveTextV1, finished_at_ms: i64) -> AgentTimelineItemDraftV1 {
    let body = match live.kind {
        AgentTimelineTextKindV1::Assistant => AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::Assistant,
            markdown: live.text,
        },
        AgentTimelineTextKindV1::Reasoning => {
            AgentTimelineItemBodyV1::Reasoning { text: live.text }
        }
        AgentTimelineTextKindV1::ToolInput => AgentTimelineItemBodyV1::ToolInput {
            json_text: live.text,
        },
    };
    AgentTimelineItemDraftV1 {
        item_id: live.item_id,
        turn_id: live.turn_id,
        client_message_id: live.client_message_id,
        provider_message_id: Some(live.provider_message_id),
        body,
        created_at_ms: finished_at_ms,
    }
}

/// Keeps what a replaced runtime had streamed without finishing it: its
/// answer and reasoning become their rows, as at the provider's own end,
/// before the replacement closes the turns they belong to (#2583). Tool input
/// cut off midway says nothing whole and goes with the rest of the stream.
async fn keep_streamed_text_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    finished_at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let rows = sqlx::query(
        r#"
        SELECT stream_id, item_id, kind, text_value, turn_id, client_message_id,
               provider_message_id, updated_at_ms
        FROM agent_timeline_live_text
        WHERE interaction_session_id = ?1
        ORDER BY stream_id
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("keep_agent_timeline_live_text", error))?;
    for row in rows {
        let live = live_text_from_row(row)?;
        if matches!(live.kind, AgentTimelineTextKindV1::ToolInput) {
            continue;
        }
        append_item_on(connection, binding, &finished_text(live, finished_at_ms)).await?;
    }
    Ok(())
}

async fn finish_text_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    provider_message_id: &AgentProviderMessageIdV1,
    finished_at_ms: i64,
    recorded_answer: Option<&str>,
) -> Result<(bool, bool), DomainStoreErrorV1> {
    let rows = sqlx::query(
        r#"
        SELECT stream_id, item_id, kind, text_value, turn_id, client_message_id,
               provider_message_id, updated_at_ms
        FROM agent_timeline_live_text
        WHERE interaction_session_id = ?1 AND provider_message_id = ?2
        ORDER BY stream_id
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(provider_message_id.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("finish_agent_timeline_live_text", error))?;
    if rows.is_empty() {
        return Ok((false, false));
    }
    let mut timeline_changed = false;
    for row in rows {
        let mut live = live_text_from_row(row)?;
        if let Some(answer) = recorded_answer
            && matches!(live.kind, AgentTimelineTextKindV1::Assistant)
        {
            live.text = answer.to_owned();
        }
        timeline_changed |=
            append_item_on(connection, binding, &finished_text(live, finished_at_ms)).await?;
    }
    sqlx::query(
        r#"
        DELETE FROM agent_timeline_live_text
        WHERE interaction_session_id = ?1 AND provider_message_id = ?2
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(provider_message_id.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("finish_agent_timeline_live_text", error))?;
    Ok((timeline_changed, true))
}

fn is_terminal_turn_lifecycle(body: &AgentTimelineItemBodyV1) -> bool {
    matches!(
        body,
        AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnCompleted
                | AgentTimelineLifecycleStateV1::TurnFailed
                | AgentTimelineLifecycleStateV1::TurnCanceled,
            ..
        }
    )
}

/// Ephemeral streamed text belongs only to an open turn: once a turn closes,
/// any abandoned live fragment for that turn is dropped in the same write
/// transaction so closed turns never pin stale drafts on the timeline.
async fn clear_turn_live_text_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    turn_id: &AgentTurnIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    let deleted = sqlx::query(
        r#"
        DELETE FROM agent_timeline_live_text
        WHERE interaction_session_id = ?1 AND turn_id = ?2
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(turn_id.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("clear_turn_live_text", error))?
    .rows_affected();
    Ok(deleted > 0)
}

/// Clears any stale turn-scoped live text left behind by an earlier turn when
/// a new turn starts in the same session.
async fn clear_other_turns_live_text_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    active_turn_id: &AgentTurnIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    let deleted = sqlx::query(
        r#"
        DELETE FROM agent_timeline_live_text
        WHERE interaction_session_id = ?1
          AND turn_id IS NOT NULL
          AND turn_id != ?2
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(active_turn_id.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("clear_stale_turn_live_text", error))?
    .rows_affected();
    Ok(deleted > 0)
}

async fn put_pending_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
    origin_provider_sequence: i64,
    request: &AgentPendingRequestDraftV1,
    updated_at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    request.validate()?;
    if let Some((existing, state, _)) =
        pending_with_state_on(connection, interaction_session_id, &request.request_id).await?
    {
        if existing.runtime == *runtime
            && same_pending_request(&existing.request, request)
            && state == "pending"
        {
            return Ok(false);
        }
        return Err(identity_conflict(
            "agent_pending_request",
            request.request_id.as_str(),
            "request ID was replayed with different content or after settlement",
        ));
    }
    let pending_count = sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COUNT(*) FROM agent_pending_requests
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND state = 'pending'
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(&runtime.runtime_generation)
    .bind(&runtime.provider_epoch)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("put_agent_pending_request", error))?;
    if pending_count
        >= i64::try_from(MAX_AGENT_PENDING_REQUESTS_V1)
            .map_err(|_| storage("pending_request_limit", "pending limit is outside i64"))?
    {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "pendingRequest.requestId",
            reason: "exceeds the per-runtime pending-request limit".into(),
        });
    }
    sqlx::query(
        r#"
        INSERT INTO agent_pending_requests (
            interaction_session_id, request_id, runtime_generation, provider_epoch,
            kind, turn_id, client_message_id, payload_json, origin_provider_sequence,
            state, outcome_json, created_at_ms, updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', NULL, ?10, ?11)
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(request.request_id.as_str())
    .bind(&runtime.runtime_generation)
    .bind(&runtime.provider_epoch)
    .bind(pending_kind(&request.kind))
    .bind(request.turn_id.as_ref().map(AgentTurnIdV1::as_str))
    .bind(request.client_message_id.as_str())
    .bind(encode("agent_pending_request_payload", &request.payload)?)
    .bind(origin_provider_sequence)
    .bind(request.created_at_ms)
    .bind(updated_at_ms.max(request.created_at_ms))
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("put_agent_pending_request", error))?;
    Ok(true)
}

async fn settle_pending_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
    request_id: &AgentInteractionRequestIdV1,
    target_state: &'static str,
    outcome: &Value,
    updated_at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let Some((request, state, stored_outcome)) =
        pending_with_state_on(connection, interaction_session_id, request_id).await?
    else {
        return Err(identity_conflict(
            "agent_pending_request",
            request_id.as_str(),
            "request is absent or no longer answerable",
        ));
    };
    if request.runtime != *runtime {
        return Err(identity_conflict(
            "agent_pending_request",
            request_id.as_str(),
            "request belongs to a stale provider runtime",
        ));
    }
    if state == target_state && stored_outcome.as_ref() == Some(outcome) {
        return Ok(false);
    }
    if state != "pending" {
        return Err(identity_conflict(
            "agent_pending_request",
            request_id.as_str(),
            "request was already settled differently",
        ));
    }
    sqlx::query(
        r#"
        UPDATE agent_pending_requests
        SET state = ?3, outcome_json = ?4, updated_at_ms = MAX(updated_at_ms, ?5)
        WHERE interaction_session_id = ?1 AND request_id = ?2
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(request_id.as_str())
    .bind(target_state)
    .bind(encode("agent_pending_outcome", outcome)?)
    .bind(updated_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("settle_agent_pending_request", error))?;
    Ok(true)
}

async fn latest_timeline_sequence(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<i64, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, i64>(
        r#"
        SELECT COALESCE(MAX(sequence), 0) FROM agent_timeline_rows
        WHERE interaction_session_id = ?1 AND timeline_epoch = ?2
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_timeline_cursor", error))
}

pub(crate) async fn timeline_cursor_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<AgentTimelineCursorV1, DomainStoreErrorV1> {
    Ok(AgentTimelineCursorV1 {
        epoch: binding.timeline_epoch.clone(),
        sequence: latest_timeline_sequence(connection, binding).await?,
    })
}

pub(crate) fn stable_item_id<T: Serialize>(
    prefix: &str,
    value: &T,
) -> Result<AgentTimelineItemIdV1, DomainStoreErrorV1> {
    AgentTimelineItemIdV1::new(format!("{prefix}-{}", fingerprint(value)?))
        .map_err(|error| storage("timeline_item_identity", error.to_string()))
}

pub(crate) async fn reconcile_pending_snapshot(
    pool: &SqlitePool,
    snapshot: &AgentPendingSnapshotV1,
) -> Result<AgentTimelineCommitReceiptV1, DomainStoreErrorV1> {
    snapshot.validate()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("reconcile_agent_pending_snapshot", error))?;
    let result = reconcile_pending_snapshot_on(&mut connection, snapshot).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("reconcile_agent_pending_snapshot", error))?;
    Ok(result)
}

async fn reconcile_pending_snapshot_on(
    connection: &mut SqliteConnection,
    snapshot: &AgentPendingSnapshotV1,
) -> Result<AgentTimelineCommitReceiptV1, DomainStoreErrorV1> {
    let binding = validate_current_runtime(
        connection,
        &snapshot.interaction_session_id,
        &snapshot.runtime,
    )
    .await?;
    let stream = sqlx::query(
        r#"
        SELECT committed_through_sequence, pending_snapshot_through_sequence
        FROM agent_provider_streams
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND retired_at_ms IS NULL
        "#,
    )
    .bind(snapshot.interaction_session_id.as_str())
    .bind(&snapshot.runtime.runtime_generation)
    .bind(&snapshot.runtime.provider_epoch)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("reconcile_agent_pending_snapshot", error))?;
    let committed_through: i64 = stream
        .try_get("committed_through_sequence")
        .map_err(|error| corrupt_row("agent_provider_streams", error))?;
    let prior_snapshot_through: i64 = stream
        .try_get("pending_snapshot_through_sequence")
        .map_err(|error| corrupt_row("agent_provider_streams", error))?;
    if snapshot.observed_through_sequence > committed_through {
        return Err(identity_conflict(
            "agent_pending_snapshot",
            snapshot.interaction_session_id.as_str(),
            "snapshot cannot precede durable commit of its observed provider events",
        ));
    }
    if snapshot.observed_through_sequence < prior_snapshot_through {
        return Ok(AgentTimelineCommitReceiptV1 {
            provider_cursor: AgentProviderCursorV1 {
                runtime: snapshot.runtime.clone(),
                committed_through_sequence: committed_through,
            },
            timeline_cursor: timeline_cursor_on(connection, &binding).await?,
            duplicate: true,
            timeline_changed: false,
            pending_changed: false,
            live_text_changed: false,
        });
    }

    let mut pending_changed = false;
    let snapshot_ids = snapshot
        .requests
        .iter()
        .map(|request| request.request_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    for request in &snapshot.requests {
        pending_changed |= converge_pending_on(
            connection,
            &snapshot.interaction_session_id,
            &snapshot.runtime,
            snapshot.observed_through_sequence,
            request,
            snapshot.observed_at_ms,
        )
        .await?;
    }
    let current_rows = sqlx::query(
        r#"
        SELECT request_id FROM agent_pending_requests
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND state = 'pending'
          AND origin_provider_sequence <= ?4
        "#,
    )
    .bind(snapshot.interaction_session_id.as_str())
    .bind(&snapshot.runtime.runtime_generation)
    .bind(&snapshot.runtime.provider_epoch)
    .bind(snapshot.observed_through_sequence)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("reconcile_agent_pending_snapshot", error))?;
    for row in current_rows {
        let request_id: String = row
            .try_get("request_id")
            .map_err(|error| corrupt_row("agent_pending_requests", error))?;
        if snapshot_ids.contains(request_id.as_str()) {
            continue;
        }
        sqlx::query(
            r#"
            UPDATE agent_pending_requests
            SET state = 'stale', updated_at_ms = MAX(updated_at_ms, ?3)
            WHERE interaction_session_id = ?1 AND request_id = ?2 AND state = 'pending'
            "#,
        )
        .bind(snapshot.interaction_session_id.as_str())
        .bind(&request_id)
        .bind(snapshot.observed_at_ms)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("reconcile_agent_pending_snapshot", error))?;
        mark_prepared_pending_answers_uncertain_on(
            connection,
            &snapshot.interaction_session_id,
            &snapshot.runtime,
            Some(request_id.as_str()),
            snapshot.observed_at_ms,
            "reconcile_agent_pending_snapshot",
        )
        .await?;
        pending_changed = true;
    }
    sqlx::query(
        r#"
        UPDATE agent_provider_streams
        SET pending_snapshot_through_sequence = MAX(pending_snapshot_through_sequence, ?4)
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND retired_at_ms IS NULL
        "#,
    )
    .bind(snapshot.interaction_session_id.as_str())
    .bind(&snapshot.runtime.runtime_generation)
    .bind(&snapshot.runtime.provider_epoch)
    .bind(snapshot.observed_through_sequence)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("reconcile_agent_pending_snapshot", error))?;
    Ok(AgentTimelineCommitReceiptV1 {
        provider_cursor: AgentProviderCursorV1 {
            runtime: snapshot.runtime.clone(),
            committed_through_sequence: committed_through,
        },
        timeline_cursor: timeline_cursor_on(connection, &binding).await?,
        duplicate: false,
        timeline_changed: false,
        pending_changed,
        live_text_changed: false,
    })
}

async fn converge_pending_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
    observed_through_sequence: i64,
    request: &AgentPendingRequestDraftV1,
    observed_at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    if let Some((existing, state, _)) =
        pending_with_state_on(connection, interaction_session_id, &request.request_id).await?
    {
        if existing.runtime != *runtime || !same_pending_request(&existing.request, request) {
            return Err(identity_conflict(
                "agent_pending_request",
                request.request_id.as_str(),
                "authoritative snapshot conflicts with the stable request identity",
            ));
        }
        if state == "pending" {
            return Ok(false);
        }
        sqlx::query(
            r#"
            UPDATE agent_pending_requests
            SET state = 'pending', outcome_json = NULL,
                updated_at_ms = MAX(updated_at_ms, ?3)
            WHERE interaction_session_id = ?1 AND request_id = ?2
            "#,
        )
        .bind(interaction_session_id.as_str())
        .bind(request.request_id.as_str())
        .bind(observed_at_ms)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("converge_agent_pending_request", error))?;
        return Ok(true);
    }
    put_pending_on(
        connection,
        interaction_session_id,
        runtime,
        observed_through_sequence,
        request,
        observed_at_ms,
    )
    .await
}

async fn mark_prepared_pending_answers_uncertain_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
    request_id: Option<&str>,
    updated_at_ms: i64,
    operation: &'static str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        r#"
        UPDATE agent_pending_answer_effects
        SET state = 'uncertain', updated_at_ms = MAX(updated_at_ms, ?5)
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND (?4 IS NULL OR request_id = ?4)
          AND state = 'prepared'
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(&runtime.runtime_generation)
    .bind(&runtime.provider_epoch)
    .bind(request_id)
    .bind(updated_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx(operation, error))?;
    Ok(())
}

pub(crate) async fn record_turn_intent(
    pool: &SqlitePool,
    intent: &AgentStartTurnIntentV1,
    origin: Option<dure_app::AgentInputOriginV1>,
) -> Result<AgentTurnEffectReceiptV1, DomainStoreErrorV1> {
    intent.validate()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("record_agent_turn_intent", error))?;
    ensure_direct_input_order_on(&mut connection, intent, DirectInput::Start).await?;
    let result = record_turn_intent_on(&mut connection, intent).await?;
    if result.newly_prepared {
        crate::agent_person_inputs::record_on(&mut connection, intent, origin).await?;
    }
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("record_agent_turn_intent", error))?;
    Ok(result)
}

pub(crate) async fn prepare_continuation_turn(
    store: &crate::SqliteDomainStore,
    request: &AgentContinueTurnRequestV1,
) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
    request.validate()?;
    let mut connection = store
        .pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("prepare_agent_continuation_turn", error))?;
    let result = prepare_continuation_on(&store.history_checks, &mut connection, request).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("prepare_agent_continuation_turn", error))?;
    Ok(result)
}

pub(crate) async fn prepare_continuation_on(
    checks: &crate::agent_history_index::Checks,
    connection: &mut SqliteConnection,
    request: &AgentContinueTurnRequestV1,
) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
    prepare_continuation_with_body_on(checks, connection, request, None).await
}

/// `body` is what the conversation shows for the input, when not the input
/// itself as the person's message.
pub(crate) async fn prepare_continuation_with_body_on(
    checks: &crate::agent_history_index::Checks,
    connection: &mut SqliteConnection,
    request: &AgentContinueTurnRequestV1,
    body: Option<AgentTimelineItemBodyV1>,
) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
    let intent = &request.intent;
    // A replay observes its original effect even if that effect advanced the
    // conversation. It must never acquire a second execution claim.
    if turn_effect_on(
        connection,
        &intent.interaction_session_id,
        &intent.client_message_id,
    )
    .await?
    .is_some()
    {
        return record_turn_intent_on(connection, intent).await.map(Some);
    }
    let binding =
        validate_current_runtime(connection, &intent.interaction_session_id, &intent.runtime)
            .await?;
    ensure_open_on(connection, &binding.agent_id).await?;
    if timeline_cursor_on(connection, &binding).await? != request.expected_cursor
        || checks.contains(&binding)
        || !automatic_turn_ready_on(connection, &binding).await?
    {
        return Ok(None);
    }
    match body {
        Some(body) => record_turn_intent_with_body_on(connection, intent, body).await,
        None => record_turn_intent_on(connection, intent).await,
    }
    .map(Some)
}

pub(crate) async fn automatic_turn_ready_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, DomainStoreErrorV1> {
    Ok(binding.history_complete
        && !crate::agent_queue::context::held(connection, &binding.interaction_session_id, true)
            .await?
        && !crate::agent_queue::has_pending_on(connection, &binding.interaction_session_id).await?
        && !crate::agent_queue::awaits_handover_on(connection, binding).await?
        && active_turn_for_session(connection, binding)
            .await?
            .is_none()
        && pending_for_runtime(
            connection,
            &binding.interaction_session_id,
            &binding.runtime,
        )
        .await?
        .is_empty()
        && !provider_process_ended_on(connection, binding).await?)
}

pub(crate) async fn record_steer_intent(
    pool: &SqlitePool,
    intent: &AgentStartTurnIntentV1,
    origin: Option<dure_app::AgentInputOriginV1>,
    notice: Option<&dure_app::AgentNoticeV1>,
) -> Result<AgentTurnEffectReceiptV1, DomainStoreErrorV1> {
    intent.validate()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("record_agent_steer_intent", error))?;
    ensure_direct_input_order_on(&mut connection, intent, DirectInput::Steer(origin)).await?;
    let result = record_steer_intent_with_policy_on(&mut connection, intent, notice, false).await?;
    if result.newly_prepared {
        crate::agent_person_inputs::record_on(&mut connection, intent, origin).await?;
    }
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("record_agent_steer_intent", error))?;
    Ok(result)
}

/// Journals a non-person background steer into a running turn only while that
/// turn carries no person input. When the active turn already carries a person
/// input, refuses before writing anything so the caller queues the background
/// input for the next turn.
pub(crate) async fn record_background_steer_intent(
    pool: &SqlitePool,
    intent: &AgentStartTurnIntentV1,
    notice: Option<&dure_app::AgentNoticeV1>,
) -> Result<AgentTurnEffectReceiptV1, DomainStoreErrorV1> {
    intent.validate()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("record_agent_background_steer_intent", error))?;
    let result = record_steer_intent_with_policy_on(&mut connection, intent, notice, true).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("record_agent_background_steer_intent", error))?;
    Ok(result)
}

/// A steer joins the RUNNING turn: one durable user row under the active
/// turn's id, no TurnStarted lifecycle row, same idempotent effect tracking.
pub(crate) async fn record_steer_intent_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
    notice: Option<&dure_app::AgentNoticeV1>,
) -> Result<AgentTurnEffectReceiptV1, DomainStoreErrorV1> {
    record_steer_intent_with_policy_on(connection, intent, notice, false).await
}

async fn record_steer_intent_with_policy_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
    notice: Option<&dure_app::AgentNoticeV1>,
    yield_to_person_turn: bool,
) -> Result<AgentTurnEffectReceiptV1, DomainStoreErrorV1> {
    if let Some(mut receipt) = turn_effect_on(
        connection,
        &intent.interaction_session_id,
        &intent.client_message_id,
    )
    .await?
    {
        if !same_start_turn_intent(&receipt.intent, intent) {
            return Err(DomainStoreErrorV1::IdempotencyConflict {
                reason: format!(
                    "client message {:?} was replayed with different steer input",
                    intent.client_message_id
                ),
            });
        }
        receipt.newly_prepared = false;
        if receipt.state == AgentTurnEffectStateV1::Prepared {
            receipt.state = AgentTurnEffectStateV1::Uncertain;
        }
        return Ok(receipt);
    }
    let binding = required_binding(connection, &intent.interaction_session_id).await?;
    ensure_open_on(connection, &binding.agent_id).await?;
    crate::agent_queue::ensure_not_queued_on(connection, intent).await?;
    let binding =
        validate_current_runtime(connection, &intent.interaction_session_id, &intent.runtime)
            .await?;
    if active_turn_for_session(connection, &binding)
        .await?
        .is_none_or(|active| active.turn_id != intent.turn_id)
    {
        return Err(DomainStoreErrorV1::IdentityConflict {
            entity: "agent_turn",
            id: intent.turn_id.to_string(),
            reason: "the steering target is no longer the active turn".into(),
        });
    }
    crate::agent_turn_stop::refuse_steer_on(connection, &binding, &intent.turn_id).await?;
    if yield_to_person_turn
        && crate::agent_person_inputs::turn_has_person_input_on(
            connection,
            &intent.interaction_session_id,
            &intent.turn_id,
        )
        .await?
    {
        return Err(DomainStoreErrorV1::IdentityConflict {
            entity: "agent_turn",
            id: intent.turn_id.to_string(),
            reason: "background input yields to an active turn carrying person input".into(),
        });
    }
    // The row is checked as any notice is when it is appended.
    let body = match notice {
        Some(notice) => AgentTimelineItemBodyV1::Notice {
            notice: notice.clone(),
            markdown: intent.input.clone(),
        },
        None => crate::child_result_notices::input_body_on(connection, intent).await?,
    };
    let user = AgentTimelineItemDraftV1 {
        item_id: stable_item_id(
            "user-message",
            &(
                intent.interaction_session_id.clone(),
                intent.client_message_id.clone(),
            ),
        )?,
        turn_id: Some(intent.turn_id.clone()),
        client_message_id: Some(intent.client_message_id.clone()),
        provider_message_id: None,
        body,
        created_at_ms: intent.requested_at_ms,
    };
    append_item_on(connection, &binding, &user).await?;
    let timeline_cursor = timeline_cursor_on(connection, &binding).await?;
    sqlx::query(
        r#"
        INSERT INTO agent_turn_effects (
            interaction_session_id, client_message_id, runtime_generation,
            provider_epoch, turn_id, intent_json, state, provider_receipt_json,
            timeline_sequence, updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'prepared',
            json_object('owner', ?9, 'background', ?10), ?7, ?8)
        "#,
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(intent.client_message_id.as_str())
    .bind(&intent.runtime.runtime_generation)
    .bind(&intent.runtime.provider_epoch)
    .bind(intent.turn_id.as_str())
    .bind(encode("agent_turn_intent", intent)?)
    .bind(timeline_cursor.sequence)
    .bind(intent.requested_at_ms)
    .bind(*OWNER)
    .bind(yield_to_person_turn)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("record_agent_steer_intent", error))?;
    Ok(AgentTurnEffectReceiptV1 {
        intent: intent.clone(),
        state: AgentTurnEffectStateV1::Prepared,
        provider_receipt: None,
        timeline_cursor,
        newly_prepared: true,
        updated_at_ms: intent.requested_at_ms,
    })
}

pub(crate) async fn record_turn_intent_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
) -> Result<AgentTurnEffectReceiptV1, DomainStoreErrorV1> {
    record_turn_intent_with_body_on(
        connection,
        intent,
        AgentTimelineItemBodyV1::Message {
            role: AgentTimelineMessageRoleV1::User,
            markdown: intent.input.clone(),
        },
    )
    .await
}

pub(crate) async fn record_goal_turn_intent_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
    objective: &str,
    goal_revision: u64,
) -> Result<AgentTurnEffectReceiptV1, DomainStoreErrorV1> {
    record_turn_intent_with_body_on(
        connection,
        intent,
        AgentTimelineItemBodyV1::GoalContinuation {
            objective: objective.into(),
            goal_revision,
        },
    )
    .await
}

pub(crate) async fn record_turn_intent_with_body_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
    body: AgentTimelineItemBodyV1,
) -> Result<AgentTurnEffectReceiptV1, DomainStoreErrorV1> {
    prepare_start_on(connection, intent, Some(body), None, false).await
}

/// A provider that acknowledges admission separately reserves just the effect.
/// Its turn and user row belong to the transaction that confirms the start.
pub(crate) async fn prepare_start_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
    body: Option<AgentTimelineItemBodyV1>,
    quiet: Option<&AgentTimelineActiveTurnV1>,
    background: bool,
) -> Result<AgentTurnEffectReceiptV1, DomainStoreErrorV1> {
    if let Some(mut receipt) = turn_effect_on(
        connection,
        &intent.interaction_session_id,
        &intent.client_message_id,
    )
    .await?
    {
        if !same_start_turn_intent(&receipt.intent, intent) {
            return Err(DomainStoreErrorV1::IdempotencyConflict {
                reason: format!(
                    "client message {:?} was replayed with different turn input",
                    intent.client_message_id
                ),
            });
        }
        receipt.newly_prepared = false;
        if receipt.state == AgentTurnEffectStateV1::Prepared {
            receipt.state = AgentTurnEffectStateV1::Uncertain;
        }
        return Ok(receipt);
    }
    let binding = required_binding(connection, &intent.interaction_session_id).await?;
    ensure_open_on(connection, &binding.agent_id).await?;
    if body.is_some() {
        crate::agent_queue::ensure_not_queued_on(connection, intent).await?;
    }
    let binding =
        validate_current_runtime(connection, &intent.interaction_session_id, &intent.runtime)
            .await?;
    // Admission and the start row share the write transaction. An earlier
    // client snapshot cannot replace work another client already admitted.
    if active_turn_for_session(connection, &binding)
        .await?
        .as_ref()
        != quiet
    {
        return Err(DomainStoreErrorV1::IdentityConflict {
            entity: "agent_turn",
            id: intent.turn_id.to_string(),
            reason: "another turn is already active in this conversation".into(),
        });
    }
    if provider_process_ended_on(connection, &binding).await? {
        return Err(DomainStoreErrorV1::IdentityConflict {
            entity: "agent_turn",
            id: intent.turn_id.to_string(),
            reason: "the provider's process has ended".into(),
        });
    }
    if let Some(body) = body {
        append_start_on(connection, &binding, intent, body).await?;
    }
    let timeline_cursor = timeline_cursor_on(connection, &binding).await?;
    sqlx::query(
        r#"
        INSERT INTO agent_turn_effects (
            interaction_session_id, client_message_id, runtime_generation,
            provider_epoch, turn_id, intent_json, state, provider_receipt_json,
            timeline_sequence, updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'prepared', json_object('owner', ?9, 'background', ?10), ?7, ?8)
        "#,
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(intent.client_message_id.as_str())
    .bind(&intent.runtime.runtime_generation)
    .bind(&intent.runtime.provider_epoch)
    .bind(intent.turn_id.as_str())
    .bind(encode("agent_turn_intent", intent)?)
    .bind(timeline_cursor.sequence)
    .bind(intent.requested_at_ms)
    .bind(*OWNER)
    .bind(background)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("record_agent_turn_intent", error))?;
    Ok(AgentTurnEffectReceiptV1 {
        intent: intent.clone(),
        state: AgentTurnEffectStateV1::Prepared,
        provider_receipt: None,
        timeline_cursor,
        newly_prepared: true,
        updated_at_ms: intent.requested_at_ms,
    })
}

async fn append_start_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    body: AgentTimelineItemBodyV1,
) -> Result<(), DomainStoreErrorV1> {
    clear_other_turns_live_text_on(connection, &binding.interaction_session_id, &intent.turn_id)
        .await?;
    let started = AgentTimelineItemDraftV1 {
        item_id: stable_item_id(
            "turn-start",
            &(
                intent.interaction_session_id.clone(),
                intent.turn_id.clone(),
            ),
        )?,
        turn_id: Some(intent.turn_id.clone()),
        client_message_id: Some(intent.client_message_id.clone()),
        provider_message_id: None,
        body: AgentTimelineItemBodyV1::Lifecycle {
            state: AgentTimelineLifecycleStateV1::TurnStarted,
            detail: None,
        },
        created_at_ms: intent.requested_at_ms,
    };
    append_item_on(connection, binding, &started).await?;
    append_user_on(connection, binding, intent, body).await
}

async fn append_user_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    body: AgentTimelineItemBodyV1,
) -> Result<(), DomainStoreErrorV1> {
    let user = AgentTimelineItemDraftV1 {
        item_id: stable_item_id(
            "user-message",
            &(
                intent.interaction_session_id.clone(),
                intent.client_message_id.clone(),
            ),
        )?,
        turn_id: Some(intent.turn_id.clone()),
        client_message_id: Some(intent.client_message_id.clone()),
        provider_message_id: None,
        body,
        created_at_ms: intent.requested_at_ms,
    };
    append_item_on(connection, binding, &user).await?;
    Ok(())
}

/// Records `notice`, which `intent`'s input is, without starting a turn.
pub(crate) async fn append_notice_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    notice: dure_app::AgentNoticeV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let item = AgentTimelineItemDraftV1 {
        item_id: stable_item_id(
            "user-message",
            &(
                intent.interaction_session_id.clone(),
                intent.client_message_id.clone(),
            ),
        )?,
        turn_id: None,
        client_message_id: Some(intent.client_message_id.clone()),
        provider_message_id: None,
        body: AgentTimelineItemBodyV1::Notice {
            notice,
            markdown: intent.input.clone(),
        },
        created_at_ms: at_ms,
    };
    append_item_on(connection, binding, &item).await?;
    Ok(())
}

pub(crate) async fn complete_turn_effect(
    pool: &SqlitePool,
    completion: &AgentCompleteTurnEffectV1,
    deferred: Option<dure_app::AgentTurnAdmission>,
    background: bool,
) -> Result<AgentTurnEffectReceiptV1, DomainStoreErrorV1> {
    completion.validate()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("complete_agent_turn_effect", error))?;
    let result = complete_turn_effect_on(&mut connection, completion, deferred, background).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("complete_agent_turn_effect", error))?;
    Ok(result)
}

async fn complete_turn_effect_on(
    connection: &mut SqliteConnection,
    completion: &AgentCompleteTurnEffectV1,
    deferred: Option<dure_app::AgentTurnAdmission>,
    background: bool,
) -> Result<AgentTurnEffectReceiptV1, DomainStoreErrorV1> {
    let binding = validate_current_runtime(
        connection,
        &completion.interaction_session_id,
        &completion.runtime,
    )
    .await?;
    let mut receipt = turn_effect_on(
        connection,
        &completion.interaction_session_id,
        &completion.client_message_id,
    )
    .await?
    .ok_or_else(|| DomainStoreErrorV1::NotFound {
        entity: "agent_turn_effect",
        id: completion.client_message_id.to_string(),
    })?;
    if receipt.intent.runtime != completion.runtime {
        return Err(identity_conflict(
            "agent_turn_effect",
            completion.client_message_id.as_str(),
            "turn belongs to a different provider runtime",
        ));
    }
    if receipt.state != AgentTurnEffectStateV1::Prepared {
        let normalized_unanswered = receipt.state == AgentTurnEffectStateV1::Failed
            && completion.state == AgentTurnEffectStateV1::Failed
            && dure_app::agent_input_is_unanswered(receipt.provider_receipt.as_ref())
            && dure_app::agent_input_is_unanswered(completion.provider_receipt.as_ref());
        if receipt.state == completion.state
            && (receipt.provider_receipt == completion.provider_receipt || normalized_unanswered)
        {
            receipt.newly_prepared = false;
            return Ok(receipt);
        }
        // The provider's own event stream can confirm an input before the
        // live command reply arrives, or after a broken transport drops that
        // reply. Never overwrite or conflict with an event-confirmed
        // acceptance on the same runtime.
        if receipt.state == AgentTurnEffectStateV1::Accepted
            && is_provider_event_acceptance(receipt.provider_receipt.as_ref())
            && (completion.state == AgentTurnEffectStateV1::Accepted
                || dure_app::agent_input_is_unanswered(completion.provider_receipt.as_ref()))
        {
            receipt.newly_prepared = false;
            return Ok(receipt);
        }
        return Err(DomainStoreErrorV1::IdempotencyConflict {
            reason: "turn effect was already completed differently".into(),
        });
    }
    let reserved = deferred.is_some();
    let timeline_sequence = if let Some(admission) = deferred {
        let intent = &receipt.intent;
        let queued = crate::agent_queue::receipt_on(
            connection,
            &intent.interaction_session_id,
            &intent.client_message_id,
        )
        .await?;
        let busy = completion
            .provider_receipt
            .as_ref()
            .is_some_and(|v| v["errorCode"] == "cloud_thread_busy");
        let mut rows = admission.rows;
        if admission.retry {
            let released = if busy {
                if queued.is_none() {
                    // A direct start is visible from prepare, just as for any
                    // other provider. Close that provisional turn atomically
                    // with its fallback. Readers show the replacement once.
                    rows.push(AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::TurnCanceled,
                        detail: None,
                    });
                }
                crate::agent_queued_steer::requeue_busy_on(
                    connection,
                    &binding,
                    &receipt,
                    completion.updated_at_ms,
                )
                .await?
            } else {
                // No cloud turn started. The original turn still owns the
                // thread and the queue head keeps its place and identity.
                crate::agent_queued_steer::release_reservation_on(
                    connection,
                    &binding,
                    intent,
                    completion.updated_at_ms,
                )
                .await?;
                rows.retain(|body| matches!(body, AgentTimelineItemBodyV1::Error { .. }));
                true
            };
            append_admission_rows_on(
                connection,
                &binding,
                intent,
                rows,
                completion.updated_at_ms,
                true,
            )
            .await?;
            if released {
                receipt.state = completion.state.clone();
                receipt
                    .provider_receipt
                    .clone_from(&completion.provider_receipt);
                receipt.timeline_cursor = timeline_cursor_on(connection, &binding).await?;
                return Ok(receipt);
            }
        } else {
            if queued.is_some() {
                let body = crate::agent_queue::confirm_dispatch_on(
                    connection,
                    &binding,
                    intent,
                    completion.updated_at_ms,
                )
                .await?;
                if dure_app::agent_input_is_unconfirmed(completion.provider_receipt.as_ref()) {
                    append_user_on(connection, &binding, intent, body).await?;
                } else {
                    append_start_on(connection, &binding, intent, body).await?;
                }
            } else if dure_app::agent_input_is_unconfirmed(completion.provider_receipt.as_ref()) {
                let lost = dure_app::CodexCloudContactLostV1::new(
                    dure_app::CodexCloudContactLostV1::UNCONFIRMED,
                    true,
                );
                rows = vec![
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::SessionExited,
                        detail: Some(encode("cloud_contact_lost", &lost)?),
                    },
                    AgentTimelineItemBodyV1::Lifecycle {
                        state: AgentTimelineLifecycleStateV1::SessionReady,
                        detail: None,
                    },
                ];
            }
            append_admission_rows_on(
                connection,
                &binding,
                intent,
                rows,
                completion.updated_at_ms,
                false,
            )
            .await?;
        }
        timeline_cursor_on(connection, &binding).await?.sequence
    } else if completion.state == AgentTurnEffectStateV1::Failed
        && let Some(sequence) =
            close_rejected_start_turn_on(connection, &binding, &receipt, completion).await?
    {
        sequence
    } else {
        receipt.timeline_cursor.sequence
    };
    receipt.state = completion.state.clone();
    receipt.provider_receipt = completion.provider_receipt.clone();
    receipt.timeline_cursor.sequence = timeline_sequence;
    receipt.updated_at_ms = completion.updated_at_ms;
    let retry_unanswered =
        !reserved && !crate::agent_spawn::runs_in_cloud_on(connection, &binding.agent_id).await?;
    write_turn_outcome_on(
        connection,
        &binding,
        &mut receipt,
        reserved,
        background,
        false,
        retry_unanswered,
    )
    .await?;
    turn_effect_on(
        connection,
        &completion.interaction_session_id,
        &completion.client_message_id,
    )
    .await?
    .ok_or_else(|| storage("turn_effect_lost", "completed turn effect disappeared"))
}

/// Internal metadata kept on a primary prepared effect while a queued batch
/// is in flight, so acceptance settles every member and refusal or lost
/// confirmation settles each member individually under its own sender kind,
/// original text, and notice (#5208).
pub(crate) struct PreparedBatchMeta {
    pub(crate) members: Vec<AgentClientMessageIdV1>,
    pub(crate) primary_input: Option<String>,
    pub(crate) primary_notice: Option<dure_app::AgentNoticeV1>,
    pub(crate) primary_protected: bool,
    pub(crate) primary_requested_at_ms: Option<i64>,
}

/// Records the secondary members of a claimed queued batch alongside `primary`,
/// binding every member's prepared effect to `primary`'s turn and timeline
/// sequence while keeping each member's own original single-message text.
pub(crate) async fn record_batch_members_on(
    connection: &mut SqliteConnection,
    primary: &AgentTurnEffectReceiptV1,
    primary_original_input: &str,
    primary_notice: Option<&dure_app::AgentNoticeV1>,
    primary_protected: bool,
    primary_requested_at_ms: i64,
    members: &[(
        AgentStartTurnIntentV1,
        Option<dure_app::AgentNoticeV1>,
        bool,
        i64,
    )],
) -> Result<(), DomainStoreErrorV1> {
    if members.is_empty() {
        return Ok(());
    }
    let session = &primary.intent.interaction_session_id;
    let member_ids: Vec<&str> = members
        .iter()
        .map(|(intent, _, _, _)| intent.client_message_id.as_str())
        .collect();
    let member_ids_json = encode("queued_batch_members", &member_ids)?;
    let primary_notice_json = primary_notice
        .map(|notice| encode("queued_batch_primary_notice", notice))
        .transpose()?;
    sqlx::query(
        r#"
        UPDATE agent_turn_effects
        SET provider_receipt_json = json_set(
            COALESCE(provider_receipt_json, '{}'),
            '$.batchMembers', json(?3),
            '$.batchPrimaryInput', ?4,
            '$.batchPrimaryNotice', CASE WHEN ?5 IS NULL THEN NULL ELSE json(?5) END,
            '$.batchPrimaryProtected', json(?6),
            '$.batchPrimaryRequestedAtMs', ?7
        )
        WHERE interaction_session_id = ?1 AND client_message_id = ?2 AND state = 'prepared'
        "#,
    )
    .bind(session.as_str())
    .bind(primary.intent.client_message_id.as_str())
    .bind(&member_ids_json)
    .bind(primary_original_input)
    .bind(primary_notice_json.as_deref())
    .bind(if primary_protected { "true" } else { "false" })
    .bind(primary_requested_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("record_queued_batch_primary", error))?;

    for (member_intent, member_notice, member_protected, member_requested_at_ms) in members {
        let member_notice_json = member_notice
            .as_ref()
            .map(|notice| encode("queued_batch_member_notice", notice))
            .transpose()?;
        sqlx::query(
            r#"
            INSERT INTO agent_turn_effects (
                interaction_session_id, client_message_id, runtime_generation,
                provider_epoch, turn_id, intent_json, state, provider_receipt_json,
                timeline_sequence, updated_at_ms
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, 'prepared',
                json_object(
                    'owner', ?9,
                    'batchPrimary', ?10,
                    'remoteNotice', CASE WHEN ?11 IS NULL THEN NULL ELSE json(?11) END,
                    'protected', json(?12),
                    'requestedAtMs', ?13
                ),
                ?7, ?8
            )
            "#,
        )
        .bind(session.as_str())
        .bind(member_intent.client_message_id.as_str())
        .bind(&member_intent.runtime.runtime_generation)
        .bind(&member_intent.runtime.provider_epoch)
        .bind(member_intent.turn_id.as_str())
        .bind(encode("agent_turn_intent", member_intent)?)
        .bind(primary.timeline_cursor.sequence)
        .bind(member_intent.requested_at_ms)
        .bind(*OWNER)
        .bind(primary.intent.client_message_id.as_str())
        .bind(member_notice_json.as_deref())
        .bind(if *member_protected { "true" } else { "false" })
        .bind(*member_requested_at_ms)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("record_queued_batch_member", error))?;
    }
    Ok(())
}

async fn read_prepared_meta_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    client_message_id: &AgentClientMessageIdV1,
) -> Result<(bool, Option<PreparedBatchMeta>), DomainStoreErrorV1> {
    let raw: Option<Option<String>> = sqlx::query_scalar(
        "SELECT provider_receipt_json FROM agent_turn_effects \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2 AND state = 'prepared'",
    )
    .bind(session.as_str())
    .bind(client_message_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_prepared_batch_meta", error))?;
    let Some(value) = raw
        .flatten()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
    else {
        return Ok((false, None));
    };
    let background = value["background"] == 1 || value["background"] == true;
    Ok((background, prepared_batch_meta(&value)?))
}

fn prepared_batch_meta(value: &Value) -> Result<Option<PreparedBatchMeta>, DomainStoreErrorV1> {
    let Some(member_values) = value
        .get("batchMembers")
        .and_then(serde_json::Value::as_array)
    else {
        return Ok(None);
    };
    let mut members = Vec::with_capacity(member_values.len());
    for entry in member_values {
        if let Some(id) = entry.as_str() {
            members
                .push(AgentClientMessageIdV1::new(id).map_err(|error| {
                    corrupt_identifier("batch member client_message_id", error)
                })?);
        }
    }
    if members.is_empty() {
        return Ok(None);
    }
    let primary_input = value
        .get("batchPrimaryInput")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let primary_notice = value
        .get("batchPrimaryNotice")
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value::<dure_app::AgentNoticeV1>(v.clone()))
        .transpose()
        .map_err(|error| serialization("queued batch primary notice", error))?;
    let primary_protected = value
        .get("batchPrimaryProtected")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let primary_requested_at_ms = value
        .get("batchPrimaryRequestedAtMs")
        .and_then(serde_json::Value::as_i64);
    Ok(Some(PreparedBatchMeta {
        members,
        primary_input,
        primary_notice,
        primary_protected,
        primary_requested_at_ms,
    }))
}

async fn read_prepared_batch_member_meta_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    member_id: &AgentClientMessageIdV1,
) -> Result<(Option<dure_app::AgentNoticeV1>, bool, Option<i64>), DomainStoreErrorV1> {
    let raw: Option<Option<String>> = sqlx::query_scalar(
        "SELECT provider_receipt_json FROM agent_turn_effects \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2 AND state = 'prepared'",
    )
    .bind(session.as_str())
    .bind(member_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_batch_member_notice", error))?;
    let Some(Some(raw)) = raw else {
        return Ok((None, false, None));
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return Ok((None, false, None));
    };
    let notice = value
        .get("remoteNotice")
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value::<dure_app::AgentNoticeV1>(v.clone()))
        .transpose()
        .map_err(|error| serialization("queued batch member notice", error))?;
    let protected = value
        .get("protected")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let requested_at_ms = value
        .get("requestedAtMs")
        .and_then(serde_json::Value::as_i64);
    Ok((notice, protected, requested_at_ms))
}

/// Finds secondary batch members of an already-settled primary effect (e.g.
/// when late provider evidence confirms an unconfirmed batch via
/// [`accept_input_on`]). Only a batch writes sibling `agent_turn_effects` rows
/// at the primary's timeline row sequence.
async fn read_settled_batch_members_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    primary: &AgentTurnEffectReceiptV1,
) -> Result<Vec<AgentClientMessageIdV1>, DomainStoreErrorV1> {
    let raw: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT sibling.client_message_id
        FROM agent_turn_effects AS sibling
        WHERE sibling.interaction_session_id = ?1
          AND sibling.timeline_sequence = ?2
          AND sibling.turn_id = ?3
          AND sibling.runtime_generation = ?4
          AND sibling.provider_epoch = ?5
          AND sibling.client_message_id != ?6
          AND sibling.state != 'accepted'
          AND EXISTS (
              SELECT 1 FROM agent_timeline_rows AS row
              WHERE row.interaction_session_id = ?1
                AND row.timeline_epoch = ?7
                AND row.sequence = ?2
                AND row.client_message_id = ?6
          )
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(primary.timeline_cursor.sequence)
    .bind(primary.intent.turn_id.as_str())
    .bind(&primary.intent.runtime.runtime_generation)
    .bind(&primary.intent.runtime.provider_epoch)
    .bind(primary.intent.client_message_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_settled_batch_members", error))?;
    raw.into_iter()
        .map(|id| {
            AgentClientMessageIdV1::new(id)
                .map_err(|error| corrupt_identifier("batch member client_message_id", error))
        })
        .collect()
}

/// A live reply and recovery settle the effect, its queue entry, the
/// sender's diagnostic and the client mark in the same transaction.
async fn write_turn_outcome_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    receipt: &mut AgentTurnEffectReceiptV1,
    reserved: bool,
    background: bool,
    from_recovery: bool,
    retry_unanswered: bool,
) -> Result<(), DomainStoreErrorV1> {
    // Read the claim and any in-flight batch metadata before the outcome
    // replaces the private prepared receipt.
    let session = &receipt.intent.interaction_session_id;
    let (prepared_background, batch_meta) =
        read_prepared_meta_on(connection, session, &receipt.intent.client_message_id).await?;
    let primary_is_drain = !reserved
        && batch_meta.is_some()
        && crate::agent_queued_steer::is_drained_on(connection, binding, &receipt.intent).await?;
    let unconfirmed = dure_app::agent_input_is_unconfirmed(receipt.provider_receipt.as_ref());
    let unanswered = dure_app::agent_input_is_unanswered(receipt.provider_receipt.as_ref());
    let batch_unanswered =
        from_recovery || receipt.state == AgentTurnEffectStateV1::Uncertain || unanswered;
    if let Some(batch) = batch_meta {
        if batch_unanswered {
            let unconfirmed_receipt = Some(serde_json::json!({
                "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
            }));
            let unanswered_receipt = Some(if from_recovery {
                serde_json::json!({
                    "errorCode": dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE,
                    "recovered": true
                })
            } else {
                serde_json::json!({
                    "errorCode": dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE
                })
            });
            let allow_requeue = !reserved && retry_unanswered;
            let primary_protected = batch.primary_protected
                || crate::agent_queued_steer::drain_sender_on(connection, binding, &receipt.intent)
                    .await?
                    == Some(true);
            let primary_requeue = allow_requeue
                && !primary_protected
                && crate::agent_queued_steer::can_requeue(&receipt.intent)
                && !crate::agent_queued_steer::original_unanswered_on(
                    connection,
                    &binding.timeline_epoch,
                    &receipt.intent,
                )
                .await?;
            let (primary_state, primary_receipt) = if primary_requeue {
                (AgentTurnEffectStateV1::Failed, unanswered_receipt.clone())
            } else {
                (
                    if from_recovery {
                        AgentTurnEffectStateV1::Uncertain
                    } else {
                        receipt.state.clone()
                    },
                    unconfirmed_receipt.clone(),
                )
            };
            sqlx::query(
                r#"
                UPDATE agent_turn_effects
                SET state = ?3, provider_receipt_json = ?4, timeline_sequence = ?5,
                    updated_at_ms = MAX(updated_at_ms, ?6)
                WHERE interaction_session_id = ?1 AND client_message_id = ?2
                "#,
            )
            .bind(session.as_str())
            .bind(receipt.intent.client_message_id.as_str())
            .bind(turn_state(&primary_state))
            .bind(optional_json(
                "agent_turn_provider_receipt",
                primary_receipt.as_ref(),
            )?)
            .bind(receipt.timeline_cursor.sequence)
            .bind(receipt.updated_at_ms)
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("complete_agent_turn_effect", error))?;
            if !reserved {
                if primary_protected || (allow_requeue && !primary_requeue) {
                    say_unconfirmed_on(connection, binding, &receipt.intent, receipt.updated_at_ms)
                        .await?;
                } else if primary_requeue {
                    let mut primary_effect = receipt.clone();
                    primary_effect.state = primary_state;
                    primary_effect.provider_receipt = primary_receipt;
                    crate::agent_queued_steer::requeue_refused_item_on(
                        connection,
                        true,
                        binding,
                        &primary_effect,
                        receipt.updated_at_ms,
                        Some(crate::agent_queued_steer::RefusedBatchMember {
                            original_input: batch.primary_input.as_deref(),
                            notice: batch.primary_notice.as_ref(),
                            requested_at_ms: batch.primary_requested_at_ms,
                            sent: false,
                        }),
                    )
                    .await?;
                }
                crate::agent_sent_inputs::drop_on(connection, &receipt.intent).await?;
            }
            for member_id in &batch.members {
                let (member_notice, meta_protected, member_requested_at_ms) =
                    read_prepared_batch_member_meta_on(connection, session, member_id).await?;
                let member_protected = meta_protected
                    || crate::agent_queued_steer::is_protected_input_on(
                        connection, session, member_id,
                    )
                    .await?;
                let member_effect = turn_effect_on(connection, session, member_id).await?;
                let member_requeue = allow_requeue
                    && !member_protected
                    && match &member_effect {
                        Some(effect) => {
                            crate::agent_queued_steer::can_requeue(&effect.intent)
                                && !crate::agent_queued_steer::original_unanswered_on(
                                    connection,
                                    &binding.timeline_epoch,
                                    &effect.intent,
                                )
                                .await?
                        }
                        None => false,
                    };
                let (member_state, member_receipt) = if member_requeue {
                    (AgentTurnEffectStateV1::Failed, unanswered_receipt.clone())
                } else {
                    (
                        if from_recovery {
                            AgentTurnEffectStateV1::Uncertain
                        } else {
                            receipt.state.clone()
                        },
                        unconfirmed_receipt.clone(),
                    )
                };
                sqlx::query(
                    r#"
                    UPDATE agent_turn_effects
                    SET state = ?3, provider_receipt_json = ?4,
                        updated_at_ms = MAX(updated_at_ms, ?5)
                    WHERE interaction_session_id = ?1 AND client_message_id = ?2
                    "#,
                )
                .bind(session.as_str())
                .bind(member_id.as_str())
                .bind(turn_state(&member_state))
                .bind(optional_json(
                    "agent_turn_provider_receipt",
                    member_receipt.as_ref(),
                )?)
                .bind(receipt.updated_at_ms)
                .execute(&mut *connection)
                .await
                .map_err(|error| map_sqlx("complete_batch_member_effect", error))?;
                if let Some(mut member_effect) = member_effect {
                    member_effect.state = member_state;
                    member_effect.provider_receipt = member_receipt;
                    if !reserved {
                        if member_protected || (allow_requeue && !member_requeue) {
                            say_unconfirmed_on(
                                connection,
                                binding,
                                &member_effect.intent,
                                receipt.updated_at_ms,
                            )
                            .await?;
                        } else if member_requeue {
                            crate::agent_queued_steer::requeue_refused_item_on(
                                connection,
                                true,
                                binding,
                                &member_effect,
                                receipt.updated_at_ms,
                                Some(crate::agent_queued_steer::RefusedBatchMember {
                                    original_input: None,
                                    notice: member_notice.as_ref(),
                                    requested_at_ms: member_requested_at_ms,
                                    sent: false,
                                }),
                            )
                            .await?;
                        }
                        crate::agent_sent_inputs::drop_on(connection, &member_effect.intent)
                            .await?;
                    }
                }
            }
            return Ok(());
        }
        let provider_receipt_json = optional_json(
            "agent_turn_provider_receipt",
            receipt.provider_receipt.as_ref(),
        )?;
        sqlx::query(
            r#"
            UPDATE agent_turn_effects
            SET state = ?3, provider_receipt_json = ?4, timeline_sequence = ?5,
                updated_at_ms = MAX(updated_at_ms, ?6)
            WHERE interaction_session_id = ?1 AND client_message_id = ?2
            "#,
        )
        .bind(session.as_str())
        .bind(receipt.intent.client_message_id.as_str())
        .bind(turn_state(&receipt.state))
        .bind(&provider_receipt_json)
        .bind(receipt.timeline_cursor.sequence)
        .bind(receipt.updated_at_ms)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("complete_agent_turn_effect", error))?;
        let is_refused_batch = !reserved && receipt.state == AgentTurnEffectStateV1::Failed;
        let primary_sent = if is_refused_batch {
            let primary_person = crate::agent_queued_steer::is_person_input_on(
                connection,
                session,
                &receipt.intent.client_message_id,
            )
            .await?;
            !primary_person
                && (batch.primary_protected
                    || crate::agent_queued_steer::drain_sender_on(
                        connection,
                        binding,
                        &receipt.intent,
                    )
                    .await?
                        == Some(true))
        } else {
            false
        };
        if !reserved {
            if receipt.state == AgentTurnEffectStateV1::Failed {
                let requeue_primary = primary_is_drain
                    || !crate::agent_queued_steer::original_refused_start_on(
                        connection,
                        &binding.timeline_epoch,
                        &receipt.intent,
                    )
                    .await?;
                if requeue_primary {
                    crate::agent_queued_steer::requeue_refused_item_on(
                        connection,
                        background || !primary_is_drain,
                        binding,
                        receipt,
                        receipt.updated_at_ms,
                        Some(crate::agent_queued_steer::RefusedBatchMember {
                            original_input: batch.primary_input.as_deref(),
                            notice: batch.primary_notice.as_ref(),
                            requested_at_ms: batch.primary_requested_at_ms,
                            sent: primary_sent,
                        }),
                    )
                    .await?;
                }
            }
            crate::agent_sent_inputs::drop_on(connection, &receipt.intent).await?;
        }
        let requeue_members = is_refused_batch;
        for member_id in &batch.members {
            let (member_notice, meta_protected, member_requested_at_ms) = if requeue_members {
                read_prepared_batch_member_meta_on(connection, session, member_id).await?
            } else {
                (None, false, None)
            };
            sqlx::query(
                r#"
                UPDATE agent_turn_effects
                SET state = ?3, provider_receipt_json = ?4,
                    updated_at_ms = MAX(updated_at_ms, ?5)
                WHERE interaction_session_id = ?1 AND client_message_id = ?2
                "#,
            )
            .bind(session.as_str())
            .bind(member_id.as_str())
            .bind(turn_state(&receipt.state))
            .bind(&provider_receipt_json)
            .bind(receipt.updated_at_ms)
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("complete_batch_member_effect", error))?;
            if let Some(member_effect) = turn_effect_on(connection, session, member_id).await? {
                if requeue_members {
                    let requeue_member = primary_is_drain
                        || !crate::agent_queued_steer::original_refused_start_on(
                            connection,
                            &binding.timeline_epoch,
                            &member_effect.intent,
                        )
                        .await?;
                    if requeue_member {
                        let member_person = crate::agent_queued_steer::is_person_input_on(
                            connection, session, member_id,
                        )
                        .await?;
                        let member_sent = !member_person
                            && (meta_protected
                                || crate::agent_queued_steer::is_protected_input_on(
                                    connection, session, member_id,
                                )
                                .await?);
                        crate::agent_queued_steer::requeue_refused_item_on(
                            connection,
                            background || !primary_is_drain,
                            binding,
                            &member_effect,
                            receipt.updated_at_ms,
                            Some(crate::agent_queued_steer::RefusedBatchMember {
                                original_input: None,
                                notice: member_notice.as_ref(),
                                requested_at_ms: member_requested_at_ms,
                                sent: member_sent,
                            }),
                        )
                        .await?;
                    }
                }
                if !reserved {
                    crate::agent_sent_inputs::drop_on(connection, &member_effect.intent).await?;
                }
            }
        }
        return Ok(());
    }
    let drain_sender = if !reserved && unanswered {
        crate::agent_queued_steer::drain_sender_on(connection, binding, &receipt.intent).await?
    } else {
        None
    };
    let background_start = !from_recovery
        && (prepared_background || reserved)
        && receipt.state == AgentTurnEffectStateV1::Failed
        && has_turn_started_on(connection, binding, &receipt.intent).await?;
    if background_start && !unanswered {
        // Dispatch heard the notice in the claim transaction. Undo it with
        // the refusal, even if the caller stopped waiting for the reply.
        crate::child_result_notices::refused_on(
            connection,
            session,
            &receipt.intent.client_message_id,
        )
        .await?;
    }
    let lost_start = background_start && unconfirmed;
    let retry_own = !reserved
        && retry_unanswered
        && unanswered
        && drain_sender != Some(true)
        && (lost_start
            || (from_recovery && background)
            || (!unconfirmed && receipt.state == AgentTurnEffectStateV1::Failed));
    let can_requeue = crate::agent_queued_steer::can_requeue(&receipt.intent);
    // The provider can report either unanswered code on a retry. A
    // first explicitly unconfirmed drain stays silent as before.
    // An input whose retry ID would exceed the identifier limit cannot be
    // requeued and settles visibly as unconfirmed instead of failing recovery.
    let give_up = (retry_own && !can_requeue)
        || ((retry_own || (drain_sender == Some(false) && unconfirmed))
            && crate::agent_queued_steer::original_unanswered_on(
                connection,
                &binding.timeline_epoch,
                &receipt.intent,
            )
            .await?);
    let tell_sender = give_up || drain_sender == Some(true);
    if tell_sender {
        receipt.provider_receipt = Some(serde_json::json!({
            "errorCode": dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE
        }));
    } else if retry_own {
        receipt.state = AgentTurnEffectStateV1::Failed;
        let mut value =
            serde_json::json!({"errorCode": dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE});
        if from_recovery {
            value["recovered"] = true.into();
        }
        receipt.provider_receipt = Some(value);
    }
    let provider_receipt_json = optional_json(
        "agent_turn_provider_receipt",
        receipt.provider_receipt.as_ref(),
    )?;
    sqlx::query(
        r#"
        UPDATE agent_turn_effects
        SET state = ?3, provider_receipt_json = ?4, timeline_sequence = ?5,
            updated_at_ms = MAX(updated_at_ms, ?6)
        WHERE interaction_session_id = ?1 AND client_message_id = ?2
        "#,
    )
    .bind(session.as_str())
    .bind(receipt.intent.client_message_id.as_str())
    .bind(turn_state(&receipt.state))
    .bind(&provider_receipt_json)
    .bind(receipt.timeline_cursor.sequence)
    .bind(receipt.updated_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("complete_agent_turn_effect", error))?;
    if !reserved {
        if tell_sender {
            // The effect keeps naming the message's own row (#4301).
            say_unconfirmed_on(connection, binding, &receipt.intent, receipt.updated_at_ms).await?;
        } else if can_requeue
            && (retry_own || (!unanswered && receipt.state == AgentTurnEffectStateV1::Failed))
        {
            crate::agent_queued_steer::requeue_refused_item_on(
                connection,
                background || lost_start,
                binding,
                receipt,
                receipt.updated_at_ms,
                None,
            )
            .await?;
        }
        // A drain kept the mark of what a client sent for the lines above.
        crate::agent_sent_inputs::drop_on(connection, &receipt.intent).await?;
    }
    Ok(())
}

/// Says under a message that its delivery could not be confirmed.
async fn say_unconfirmed_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    append_admission_rows_on(
        connection,
        binding,
        intent,
        vec![AgentTimelineItemBodyV1::Error {
            code: dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE.into(),
            message: dure_app::AGENT_INPUT_UNCONFIRMED_WORDS.into(),
        }],
        at_ms,
        false,
    )
    .await
}

/// Leaves `message`, which its provider had acknowledged, as one of which
/// nobody knows whether the agent has it, as a send that nobody answered is
/// left: its record says so, and a row under it says so. Dure does that where
/// it withdraws the notice of a cut turn that would have given the message
/// again (#5068), so the message's sender decides whether to send it again.
/// False for a message without an acknowledged record, and for one that read
/// so before, until its provider's own record named it: that provider has
/// it, and the rows that said both stand. [`accept_input_on`] says the
/// second of them once.
pub(crate) async fn leave_unconfirmed_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    message: &AgentClientMessageIdV1,
    at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let failed = |error| map_sqlx("leave_agent_input_unconfirmed", error);
    let session = &binding.interaction_session_id;
    let Some(effect) = turn_effect_on(connection, session, message).await? else {
        return Ok(false);
    };
    if effect.state != AgentTurnEffectStateV1::Accepted {
        return Ok(false);
    }
    let confirmed = stable_item_id("delivery-confirmed", &(session, message))?;
    let settled: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_timeline_rows \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2 \
           AND (item_id = ?4 \
             OR (body_type = 'error' AND json_extract(body_json, '$.code') = ?3)))",
    )
    .bind(session.as_str())
    .bind(message.as_str())
    .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    .bind(confirmed.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(failed)?;
    if settled {
        return Ok(false);
    }
    sqlx::query(
        "UPDATE agent_turn_effects SET state = 'uncertain', \
         provider_receipt_json = json_object('errorCode', ?3), \
         updated_at_ms = MAX(updated_at_ms, ?4) \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2",
    )
    .bind(session.as_str())
    .bind(message.as_str())
    .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    .bind(at_ms)
    .execute(&mut *connection)
    .await
    .map_err(failed)?;
    say_unconfirmed_on(connection, binding, &effect.intent, at_ms).await?;
    Ok(true)
}

/// Use the same user or notice row and diagnostic as an unanswered probe.
/// The old effect is already uncertain and cannot be completed on this runtime.
pub(crate) async fn settle_unanswered_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let body = crate::agent_queue::confirm_dispatch_on(connection, binding, intent, at_ms).await?;
    append_user_on(connection, binding, intent, body).await?;
    append_admission_rows_on(
        connection,
        binding,
        intent,
        vec![AgentTimelineItemBodyV1::Error {
            code: dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE.into(),
            message: "Codex Cloud did not confirm the turn.".into(),
        }],
        at_ms,
        false,
    )
    .await
}

async fn append_admission_rows_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    rows: Vec<AgentTimelineItemBodyV1>,
    at_ms: i64,
    waiting: bool,
) -> Result<(), DomainStoreErrorV1> {
    for (index, body) in rows.into_iter().enumerate() {
        let item_id = stable_item_id(
            "admission",
            &(
                &intent.interaction_session_id,
                &intent.client_message_id,
                waiting,
                index,
                &body,
            ),
        )?;
        if waiting
            && sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM agent_timeline_rows \
                 WHERE interaction_session_id = ?1 AND item_id = ?2)",
            )
            .bind(intent.interaction_session_id.as_str())
            .bind(item_id.as_str())
            .fetch_one(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_admission_diagnostic", error))?
        {
            continue;
        }
        append_item_on(
            connection,
            binding,
            &AgentTimelineItemDraftV1 {
                item_id,
                turn_id: Some(intent.turn_id.clone()),
                client_message_id: Some(intent.client_message_id.clone()),
                provider_message_id: None,
                body,
                created_at_ms: at_ms,
            },
        )
        .await?;
    }
    Ok(())
}

/// Closes the running turn that the failed start of `receipt` began, and
/// returns the row its effect names then: the one that closed the turn. Where
/// nobody knows whether a local agent has the message, a row under it says so
/// first, and the effect goes on naming the message's own row (#4301). An
/// agent in a cloud writes its own words for that. `None` when the start began
/// no turn that runs.
async fn close_rejected_start_turn_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    receipt: &AgentTurnEffectReceiptV1,
    completion: &AgentCompleteTurnEffectV1,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    let unconfirmed = dure_app::agent_input_is_unconfirmed(completion.provider_receipt.as_ref())
        && !crate::agent_spawn::runs_in_cloud_on(connection, &binding.agent_id).await?;
    close_unconfirmed_start_turn_on(
        connection,
        binding,
        receipt,
        completion.updated_at_ms,
        unconfirmed,
    )
    .await
}

async fn close_unconfirmed_start_turn_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    receipt: &AgentTurnEffectReceiptV1,
    failed_at_ms: i64,
    unconfirmed: bool,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    let Some(active_turn) = active_turn_for_session(connection, binding)
        .await?
        .filter(|turn| turn.client_message_id == receipt.intent.client_message_id)
    else {
        return Ok(None);
    };
    if unconfirmed {
        say_unconfirmed_on(connection, binding, &receipt.intent, failed_at_ms).await?;
    }
    let turn_id = active_turn.turn_id;
    let appended = append_item_on(
        connection,
        binding,
        &AgentTimelineItemDraftV1 {
            item_id: closed_start_item_id(
                &binding.interaction_session_id,
                &active_turn.client_message_id,
            )?,
            turn_id: Some(turn_id.clone()),
            client_message_id: Some(active_turn.client_message_id),
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::Lifecycle {
                state: AgentTimelineLifecycleStateV1::TurnFailed,
                detail: Some(
                    dure_app::AgentTurnFailureReasonV1::ProviderError
                        .as_token()
                        .into(),
                ),
            },
            created_at_ms: failed_at_ms,
        },
    )
    .await?;
    if !appended {
        return Ok(None);
    }
    clear_turn_live_text_on(connection, &binding.interaction_session_id, &turn_id).await?;
    Ok(Some(if unconfirmed {
        receipt.timeline_cursor.sequence
    } else {
        timeline_cursor_on(connection, binding).await?.sequence
    }))
}

pub(crate) async fn prepare_pending_answer(
    pool: &SqlitePool,
    intent: &AgentPendingAnswerIntentV1,
) -> Result<AgentPendingAnswerReceiptV1, DomainStoreErrorV1> {
    intent.validate()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("prepare_agent_pending_answer", error))?;
    let result = prepare_pending_answer_on(&mut connection, intent).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("prepare_agent_pending_answer", error))?;
    Ok(result)
}

async fn prepare_pending_answer_on(
    connection: &mut SqliteConnection,
    intent: &AgentPendingAnswerIntentV1,
) -> Result<AgentPendingAnswerReceiptV1, DomainStoreErrorV1> {
    if let Some(mut receipt) = pending_answer_on(connection, &intent.idempotency_key).await? {
        if !same_pending_answer_intent(&receipt.intent, intent) {
            return Err(DomainStoreErrorV1::IdempotencyConflict {
                reason: "pending-answer key was replayed with different input".into(),
            });
        }
        receipt.newly_prepared = false;
        return Ok(receipt);
    }
    let binding = required_binding(connection, &intent.interaction_session_id).await?;
    ensure_open_on(connection, &binding.agent_id).await?;
    validate_current_runtime(connection, &intent.interaction_session_id, &intent.runtime).await?;
    let Some((request, state, _)) = pending_with_state_on(
        connection,
        &intent.interaction_session_id,
        &intent.request_id,
    )
    .await?
    else {
        return Err(identity_conflict(
            "agent_pending_answer",
            intent.request_id.as_str(),
            "pending request does not exist",
        ));
    };
    if state != "pending"
        || request.runtime != intent.runtime
        || request.request.client_message_id != intent.client_message_id
    {
        return Err(identity_conflict(
            "agent_pending_answer",
            intent.request_id.as_str(),
            "pending request identity is stale",
        ));
    }
    sqlx::query(
        r#"
        INSERT INTO agent_pending_answer_effects (
            idempotency_key, interaction_session_id, request_id, runtime_generation,
            provider_epoch, intent_json, request_json, state, provider_receipt_json,
            updated_at_ms
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'prepared', NULL, ?8)
        "#,
    )
    .bind(&intent.idempotency_key)
    .bind(intent.interaction_session_id.as_str())
    .bind(intent.request_id.as_str())
    .bind(&intent.runtime.runtime_generation)
    .bind(&intent.runtime.provider_epoch)
    .bind(encode("agent_pending_answer_intent", intent)?)
    .bind(encode("agent_pending_request", &request)?)
    .bind(intent.requested_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("prepare_agent_pending_answer", error))?;
    Ok(AgentPendingAnswerReceiptV1 {
        intent: intent.clone(),
        request,
        state: AgentPendingAnswerStateV1::Prepared,
        provider_receipt: None,
        newly_prepared: true,
        updated_at_ms: intent.requested_at_ms,
    })
}

pub(crate) async fn complete_pending_answer(
    pool: &SqlitePool,
    completion: &AgentCompletePendingAnswerV1,
) -> Result<AgentPendingAnswerReceiptV1, DomainStoreErrorV1> {
    completion.validate()?;
    let mut connection = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("complete_agent_pending_answer", error))?;
    let result = complete_pending_answer_on(&mut connection, completion).await?;
    connection
        .commit()
        .await
        .map_err(|error| map_sqlx("complete_agent_pending_answer", error))?;
    Ok(result)
}

async fn complete_pending_answer_on(
    connection: &mut SqliteConnection,
    completion: &AgentCompletePendingAnswerV1,
) -> Result<AgentPendingAnswerReceiptV1, DomainStoreErrorV1> {
    let mut receipt = pending_answer_on(connection, &completion.idempotency_key)
        .await?
        .ok_or_else(|| DomainStoreErrorV1::NotFound {
            entity: "agent_pending_answer",
            id: completion.idempotency_key.clone(),
        })?;
    if receipt.state != AgentPendingAnswerStateV1::Prepared {
        if receipt.state == completion.state
            && receipt.provider_receipt == completion.provider_receipt
        {
            receipt.newly_prepared = false;
            return Ok(receipt);
        }
        return Err(DomainStoreErrorV1::IdempotencyConflict {
            reason: "pending answer was already completed differently".into(),
        });
    }
    let binding = validate_current_runtime(
        connection,
        &receipt.intent.interaction_session_id,
        &receipt.intent.runtime,
    )
    .await?;
    sqlx::query(
        r#"
        UPDATE agent_pending_answer_effects
        SET state = ?2, provider_receipt_json = ?3, updated_at_ms = MAX(updated_at_ms, ?4)
        WHERE idempotency_key = ?1
        "#,
    )
    .bind(&completion.idempotency_key)
    .bind(pending_answer_state(&completion.state))
    .bind(optional_json(
        "agent_pending_answer_provider_receipt",
        completion.provider_receipt.as_ref(),
    )?)
    .bind(completion.updated_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("complete_agent_pending_answer", error))?;
    if completion.state == AgentPendingAnswerStateV1::Succeeded {
        append_item_on(
            connection,
            &binding,
            &AgentTimelineItemDraftV1 {
                item_id: stable_item_id(
                    "pending-answer",
                    &(
                        &receipt.intent.interaction_session_id,
                        &completion.idempotency_key,
                    ),
                )?,
                turn_id: receipt.request.request.turn_id.clone(),
                client_message_id: Some(receipt.intent.client_message_id.clone()),
                provider_message_id: None,
                body: AgentTimelineItemBodyV1::PendingAnswer {
                    idempotency_key: completion.idempotency_key.clone(),
                    request: Box::new(receipt.request.clone()),
                    answer: receipt.intent.answer.clone(),
                },
                created_at_ms: completion.updated_at_ms,
            },
        )
        .await?;
        settle_pending_on(
            connection,
            &receipt.intent.interaction_session_id,
            &receipt.intent.runtime,
            &receipt.intent.request_id,
            "resolved",
            completion.provider_receipt.as_ref().unwrap_or(&Value::Null),
            completion.updated_at_ms,
        )
        .await?;
    }
    pending_answer_on(connection, &completion.idempotency_key)
        .await?
        .ok_or_else(|| {
            storage(
                "pending_answer_lost",
                "completed pending answer disappeared",
            )
        })
}

/// With `shown`, the page as a client shows it
/// ([`crate::agent_deleted_messages::show_on`]).
pub(crate) async fn read(
    pool: &SqlitePool,
    request: &AgentTimelineReadRequestV1,
    shown: bool,
) -> Result<AgentTimelineReadV1, DomainStoreErrorV1> {
    request.validate()?;
    // SQLite's plain BEGIN is already deferred. sqlx 0.8 confirms a custom
    // BEGIN statement with a second worker round trip after the worker has
    // started the transaction, and a read cancelled during that round trip
    // returns its pooled connection inside a transaction that no guard will
    // roll back. Plain BEGIN hands back the rollback guard as soon as the
    // worker acknowledges it.
    let mut transaction = pool
        .begin()
        .await
        .map_err(|error| map_sqlx("read_agent_timeline", error))?;
    let mut result = read_on(&mut transaction, request).await?;
    if shown && let AgentTimelineReadV1::Page { page } = &mut result {
        let page = &mut **page;
        crate::agent_deleted_messages::show_on(&mut transaction, &page.binding, &mut page.rows)
            .await?;
    }
    transaction
        .commit()
        .await
        .map_err(|error| map_sqlx("read_agent_timeline", error))?;
    Ok(result)
}

async fn read_on(
    connection: &mut SqliteConnection,
    request: &AgentTimelineReadRequestV1,
) -> Result<AgentTimelineReadV1, DomainStoreErrorV1> {
    let binding = required_binding(connection, &request.interaction_session_id).await?;
    if let Some(cursor) = &request.cursor
        && cursor.epoch != binding.timeline_epoch
    {
        return Ok(AgentTimelineReadV1::Reset {
            binding: Box::new(binding),
            reason: "stale_cursor".into(),
        });
    }
    let fetch_limit = i64::try_from(request.limit + 1)
        .map_err(|_| storage("timeline_page_limit", "page limit is outside SQLite i64"))?;
    let mut rows = match request.direction {
        AgentTimelineReadDirectionV1::After => {
            sqlx::query(
                r#"
                SELECT timeline_epoch, sequence, item_id, turn_id, client_message_id,
                       provider_message_id, body_json, created_at_ms
                FROM agent_timeline_rows
                WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence > ?3
                ORDER BY sequence ASC LIMIT ?4
                "#,
            )
            .bind(request.interaction_session_id.as_str())
            .bind(binding.timeline_epoch.as_str())
            .bind(request.cursor.as_ref().expect("validated cursor").sequence)
            .bind(fetch_limit)
            .fetch_all(&mut *connection)
            .await
        }
        AgentTimelineReadDirectionV1::Before => {
            sqlx::query(
                r#"
                SELECT timeline_epoch, sequence, item_id, turn_id, client_message_id,
                       provider_message_id, body_json, created_at_ms
                FROM agent_timeline_rows
                WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence < ?3
                ORDER BY sequence DESC LIMIT ?4
                "#,
            )
            .bind(request.interaction_session_id.as_str())
            .bind(binding.timeline_epoch.as_str())
            .bind(request.cursor.as_ref().expect("validated cursor").sequence)
            .bind(fetch_limit)
            .fetch_all(&mut *connection)
            .await
        }
        AgentTimelineReadDirectionV1::Tail => {
            sqlx::query(
                r#"
                SELECT timeline_epoch, sequence, item_id, turn_id, client_message_id,
                       provider_message_id, body_json, created_at_ms
                FROM agent_timeline_rows
                WHERE interaction_session_id = ?1 AND timeline_epoch = ?2
                ORDER BY sequence DESC LIMIT ?3
                "#,
            )
            .bind(request.interaction_session_id.as_str())
            .bind(binding.timeline_epoch.as_str())
            .bind(fetch_limit)
            .fetch_all(&mut *connection)
            .await
        }
    }
    .map_err(|error| map_sqlx("read_agent_timeline", error))?;
    let has_more = rows.len() > request.limit;
    rows.truncate(request.limit);
    let descending = matches!(
        request.direction,
        AgentTimelineReadDirectionV1::Before | AgentTimelineReadDirectionV1::Tail
    );
    if descending {
        rows.reverse();
    }
    let rows = rows
        .into_iter()
        .map(timeline_row_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    let latest_cursor = timeline_cursor_on(connection, &binding).await?;
    let final_cursor = match request.direction {
        AgentTimelineReadDirectionV1::After => AgentTimelineCursorV1 {
            epoch: binding.timeline_epoch.clone(),
            sequence: rows.last().map_or_else(
                || request.cursor.as_ref().expect("validated cursor").sequence,
                |row| row.cursor.sequence,
            ),
        },
        AgentTimelineReadDirectionV1::Before => rows
            .first()
            .map(|row| row.cursor.clone())
            .unwrap_or_else(|| request.cursor.as_ref().expect("validated cursor").clone()),
        AgentTimelineReadDirectionV1::Tail => latest_cursor,
    };
    let rows =
        crate::remote_message_notices::project_replaced_steers(connection, &binding, rows).await?;
    let live_text = live_text_for_session(connection, &binding.interaction_session_id).await?;
    let pending_requests = pending_for_runtime(
        connection,
        &binding.interaction_session_id,
        &binding.runtime,
    )
    .await?;
    let active_turn = active_turn_for_session(connection, &binding).await?;
    let mut latest_failure = latest_failure_on(connection, &binding).await?;
    let recovery = crate::agent_recovery::latest_on(connection, &binding).await?;
    if let Some(failure) = &mut latest_failure {
        failure.held_until_ms =
            crate::agent_recovery::held_until_on(connection, &binding, failure, recovery.as_ref())
                .await?;
    }
    let goal = crate::agent_goals::read_on(connection, &binding.agent_id).await?;
    let queued_inputs =
        crate::agent_queue::pending_on(connection, &binding.interaction_session_id, 0).await?;
    Ok(AgentTimelineReadV1::Page {
        page: Box::new(AgentTimelinePageV1 {
            binding,
            rows,
            live_text,
            pending_requests,
            active_turn,
            latest_failure,
            recovery,
            goal,
            queued_inputs,
            final_cursor,
            has_more,
        }),
    })
}

/// Current turn ownership is independent of pagination and failure classification.
/// An end its provider told late is not the latest ([`ended_behind_another_on`]).
pub(crate) async fn latest_turn_boundary_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<AgentTimelineRowV1>, DomainStoreErrorV1> {
    let mut before = i64::MAX;
    loop {
        let row = sqlx::query(LATEST_TURN_BOUNDARY_SQL)
            .bind(binding.interaction_session_id.as_str())
            .bind(binding.timeline_epoch.as_str())
            .bind(before)
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_agent_latest_failure", error))?;
        let Some(row) = row.map(timeline_row_from_row).transpose()? else {
            return Ok(None);
        };
        if !ended_behind_another_on(connection, binding, &row).await? {
            return Ok(Some(row));
        }
        before = row.cursor.sequence;
    }
}

/// Whether `row` ends a turn after another one began: what a provider's
/// history tells of a turn the conversation has gone on from (#4817).
pub(crate) async fn ended_behind_another_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    row: &AgentTimelineRowV1,
) -> Result<bool, DomainStoreErrorV1> {
    let Some(turn_id) = row
        .item
        .turn_id
        .as_ref()
        .filter(|_| is_terminal_turn_lifecycle(&row.item.body))
    else {
        return Ok(false);
    };
    sqlx::query_scalar(ENDED_BEHIND_ANOTHER_SQL)
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(row.cursor.sequence)
        .bind(turn_id.as_str())
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_late_turn_end", error))
}

/// Whether the turn that began last before ?3 names another one than ?4, which
/// had begun before it.
pub(crate) const ENDED_BEHIND_ANOTHER_SQL: &str = "SELECT COALESCE((\
    SELECT began.turn_id <> ?4 AND EXISTS(\
        SELECT 1 FROM agent_timeline_rows AS own \
        WHERE own.interaction_session_id = ?1 AND own.timeline_epoch = ?2 \
          AND own.body_type = 'lifecycle' AND own.lifecycle_state = 'turn_started' \
          AND own.sequence < began.sequence AND own.turn_id = ?4) \
    FROM agent_timeline_rows AS began \
    WHERE began.interaction_session_id = ?1 AND began.timeline_epoch = ?2 \
      AND began.body_type = 'lifecycle' AND began.lifecycle_state = 'turn_started' \
      AND began.sequence < ?3 \
    ORDER BY began.sequence DESC LIMIT 1), 0)";

/// Whether turns followed the failure `item_id` names, each begun by the
/// provider itself: no message anyone sent, and no turn that failed or was
/// stopped. A notice of Dure's is not a message here.
pub(crate) async fn only_unwritten_turns_after_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    item_id: &AgentTimelineItemIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, Option<bool>>(
        "SELECT MIN(COALESCE(lifecycle_state \
             IN ('turn_started', 'turn_completed'), 0)) \
         FROM agent_timeline_rows \
         WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 \
         AND sequence > (SELECT sequence FROM agent_timeline_rows \
             WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND item_id = ?3) \
         AND ((body_type = 'message' AND json_extract(body_json, '$.role') = 'user') \
           OR (body_type = 'lifecycle' \
               AND lifecycle_state IN \
                 ('turn_started', 'turn_completed', 'turn_failed', 'turn_canceled')))",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(item_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map(|only| only.unwrap_or(false))
    .map_err(|error| map_sqlx("read_agent_unwritten_turns", error))
}

pub(crate) async fn latest_failure_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<AgentTimelineFailureV1>, DomainStoreErrorV1> {
    let Some(failure) = latest_turn_boundary_on(connection, binding).await? else {
        return Ok(None);
    };
    let AgentTimelineItemBodyV1::Lifecycle {
        state: AgentTimelineLifecycleStateV1::TurnFailed,
        detail: Some(detail),
    } = &failure.item.body
    else {
        return Ok(None);
    };
    let Some(reason) = dure_app::AgentTurnFailureReasonV1::from_token(detail) else {
        return Ok(None);
    };
    // A turn its runtime's replacement closed failed for that replacement
    // alone. Once the replacement's session is ready — or exited cleanly
    // (code 0, no signal) in older builds that did not record `session_ready`
    // — the conversation is no longer in error; the failed turn's row stays
    // where it is. A replacement that never comes up keeps it.
    if reason == dure_app::AgentTurnFailureReasonV1::RuntimeReplaced
        && session_recovered_or_exited_cleanly_after_on(
            connection,
            binding,
            failure.cursor.sequence,
        )
        .await?
    {
        return Ok(None);
    }
    if went_on_after_on(connection, binding, &failure).await? {
        return Ok(None);
    }
    let user_input = failed_input_on(
        connection,
        binding,
        failure.cursor.sequence,
        failure.item.turn_id.as_ref().map(|id| id.as_str()),
        failure
            .item
            .client_message_id
            .as_ref()
            .map(|id| id.as_str()),
    )
    .await?
    .map(|(text, _)| text);
    Ok(Some(AgentTimelineFailureV1 {
        item_id: failure.item.item_id,
        created_at_ms: failure.item.created_at_ms,
        reason,
        user_input,
        held_until_ms: None,
    }))
}

/// The message the failed turn answered (`FAILED_INPUT_SQL`), for the
/// failure row at `sequence` that names `turn_id` and `client_message_id`.
/// A message its sender deleted since is not it, the failure's own neither
/// (#5119), and neither is Dure's notice of a cut turn that holds such a
/// message: what a failed turn offers for sending again, and what a recovery
/// gives its agent again, is the newest that still stands, or nothing.
async fn failed_input_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    sequence: i64,
    turn_id: Option<&str>,
    client_message_id: Option<&str>,
) -> Result<Option<(String, Option<String>)>, DomainStoreErrorV1> {
    let mut before = sequence;
    loop {
        let taken = sqlx::query_as::<_, (String, Option<String>, i64)>(FAILED_INPUT_SQL)
            .bind(binding.interaction_session_id.as_str())
            .bind(binding.timeline_epoch.as_str())
            .bind(before)
            .bind(turn_id)
            .bind(client_message_id)
            .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_agent_failed_input", error))?;
        let Some((markdown, id, at)) = taken else {
            return Ok(None);
        };
        let id = id.as_deref();
        let gone =
            crate::agent_deleted_messages::holds_deleted_on(connection, binding, id, &markdown);
        if !gone.await? {
            return Ok(Some((markdown, id.map(str::to_owned))));
        }
        before = at;
    }
}

/// What `AgentTimelineFailureV1::user_input` reads now for the failure row
/// `item_id`, which need not be the newest turn boundary any more.
pub(crate) async fn failed_input_of_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    item_id: &AgentTimelineItemIdV1,
) -> Result<Option<(String, Option<String>)>, DomainStoreErrorV1> {
    let Some((sequence, turn_id, client_message_id)) =
        sqlx::query_as::<_, (i64, Option<String>, Option<String>)>(
            "SELECT sequence, turn_id, client_message_id FROM agent_timeline_rows \
             WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND item_id = ?3",
        )
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(item_id.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_failure_row", error))?
    else {
        return Ok(None);
    };
    failed_input_on(
        connection,
        binding,
        sequence,
        turn_id.as_deref(),
        client_message_id.as_deref(),
    )
    .await
}

/// Whether a provider session became ready, or exited cleanly (exit code 0,
/// no signal), in the conversation after the row at `sequence`.
async fn session_recovered_or_exited_cleanly_after_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    sequence: i64,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS (SELECT 1 FROM agent_timeline_rows \
         WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence > ?3 \
         AND body_type = 'lifecycle' \
         AND (lifecycle_state = 'session_ready' \
              OR (lifecycle_state = 'session_exited' \
                  AND CASE WHEN json_valid(json_extract(body_json, '$.detail')) \
                      THEN json_extract(json_extract(body_json, '$.detail'), '$.code') = 0 \
                       AND json_extract(json_extract(body_json, '$.detail'), '$.signal') IS NULL \
                      ELSE 0 END)))",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(sequence)
    .fetch_one(&mut *connection)
    .await
    .map(|exists| exists != 0)
    .map_err(|error| map_sqlx("read_agent_session_ready", error))
}

// Only lifecycle rows participate; two ready rows already end any turn.
pub(crate) const ACTIVE_TURN_SQL: &str = r#"
        WITH latest_start AS (
            SELECT sequence, turn_id, client_message_id
            FROM agent_timeline_rows
            WHERE interaction_session_id = ?1
              AND timeline_epoch = ?2
              AND body_type = 'lifecycle'
              AND lifecycle_state = 'turn_started'
              AND turn_id IS NOT NULL
              AND client_message_id IS NOT NULL
            ORDER BY sequence DESC
            LIMIT 1
        )
        SELECT started.turn_id, started.client_message_id
        FROM latest_start AS started
        WHERE NOT EXISTS (
            SELECT 1
            FROM agent_timeline_rows AS terminal
            WHERE terminal.interaction_session_id = ?1
              AND terminal.timeline_epoch = ?2
              AND terminal.sequence > started.sequence
              AND terminal.body_type = 'lifecycle'
              AND terminal.lifecycle_state IN (
                  'turn_completed', 'turn_failed', 'turn_canceled'
              )
              AND (
                  terminal.turn_id IS NOT NULL
                  OR terminal.client_message_id IS NOT NULL
              )
              AND (
                  terminal.turn_id IS NULL
                  OR terminal.turn_id = started.turn_id
              )
              AND (
                  terminal.client_message_id IS NULL
                  OR terminal.client_message_id = started.client_message_id
              )
        )
          AND NOT EXISTS (
              SELECT 1
              FROM agent_timeline_rows AS stopped
              WHERE stopped.interaction_session_id = ?1
                AND stopped.timeline_epoch = ?2
                AND stopped.sequence > started.sequence
                AND stopped.body_type = 'lifecycle'
                AND stopped.lifecycle_state IN (
                    'session_failed', 'session_exited'
                )
          )
          AND (
              SELECT COUNT(*) FROM (
                  SELECT 1 FROM agent_timeline_rows AS ready
                  WHERE ready.interaction_session_id = ?1
                    AND ready.timeline_epoch = ?2
                    AND ready.sequence > started.sequence
                    AND ready.body_type = 'lifecycle'
                    AND ready.lifecycle_state = 'session_ready'
                  LIMIT 2
              )
          ) <= CASE COALESCE((
              SELECT previous.lifecycle_state
              FROM agent_timeline_rows AS previous INDEXED BY agent_timeline_rows_lifecycle_sequence
              WHERE previous.interaction_session_id = ?1
                AND previous.timeline_epoch = ?2
                AND previous.sequence < started.sequence
                AND previous.body_type = 'lifecycle'
                AND previous.lifecycle_state IN (
                    'session_ready', 'session_failed', 'session_exited'
                )
              ORDER BY previous.sequence DESC
              LIMIT 1
          ), 'session_exited')
              WHEN 'session_ready' THEN 0
              ELSE 1
          END
        "#;

pub(crate) async fn active_turn_for_session(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<AgentTimelineActiveTurnV1>, DomainStoreErrorV1> {
    let row = sqlx::query(ACTIVE_TURN_SQL)
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_agent_timeline_active_turn", error))?;
    row.map(|row| {
        Ok(AgentTimelineActiveTurnV1 {
            turn_id: parse_id(
                "agent_timeline_rows.turn_id",
                row.try_get("turn_id")
                    .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
                AgentTurnIdV1::new,
            )?,
            client_message_id: parse_id(
                "agent_timeline_rows.client_message_id",
                row.try_get("client_message_id")
                    .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
                AgentClientMessageIdV1::new,
            )?,
        })
    })
    .transpose()
}

/// Whether the provider's process has ended and none is up since: the newest
/// session row of the timeline is the exit status its host recorded
/// ([`dure_app::provider_process_exited`]). That row ends the running turn
/// for every reader, and it closes the start too (#3633): the provider's
/// commands stay registered for a moment after it, and a turn started then is
/// spent on a process that is gone. The session start that every structured
/// provider records once it is up opens the conversation again. So a provider
/// that records its process exit must write its session start at every
/// launch, or input waits for a provider that is up.
pub(crate) async fn provider_process_ended_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, DomainStoreErrorV1> {
    let newest: Option<(String, Option<String>)> = sqlx::query_as(
        r#"
        SELECT lifecycle_state, json_extract(body_json, '$.detail')
        FROM agent_timeline_rows INDEXED BY agent_timeline_rows_lifecycle_sequence
        WHERE interaction_session_id = ?1
          AND timeline_epoch = ?2
          AND body_type = 'lifecycle'
          AND lifecycle_state IN ('session_ready', 'session_failed', 'session_exited')
        ORDER BY sequence DESC
        LIMIT 1
        "#,
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_session_lifecycle", error))?;
    Ok(newest.is_some_and(|(state, detail)| {
        state == "session_exited" && dure_app::provider_process_exited(detail.as_deref())
    }))
}

async fn live_text_for_session(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
) -> Result<Vec<AgentTimelineLiveTextV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(
        r#"
        SELECT stream_id, item_id, kind, text_value, turn_id, client_message_id,
               provider_message_id, updated_at_ms
        FROM agent_timeline_live_text
        WHERE interaction_session_id = ?1
        ORDER BY stream_id
        LIMIT ?2
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(
        i64::try_from(MAX_AGENT_TIMELINE_LIVE_TEXT_HEADS_V1 + 1)
            .map_err(|_| storage("timeline_live_text_limit", "live-head limit is outside i64"))?,
    )
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_timeline_live_text", error))?;
    if rows.len() > MAX_AGENT_TIMELINE_LIVE_TEXT_HEADS_V1 {
        return Err(storage(
            "corrupt_agent_timeline_live_text",
            "stored live-head count exceeds its bound",
        ));
    }
    rows.into_iter().map(live_text_from_row).collect()
}

pub(crate) async fn pending_for_runtime(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
) -> Result<Vec<AgentPendingRequestV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(
        r#"
        SELECT interaction_session_id, request_id, runtime_generation, provider_epoch,
               kind, turn_id, client_message_id, payload_json, state, outcome_json,
               created_at_ms, updated_at_ms
        FROM agent_pending_requests
        WHERE interaction_session_id = ?1
          AND runtime_generation = ?2
          AND provider_epoch = ?3
          AND state = 'pending'
        ORDER BY created_at_ms, request_id
        LIMIT ?4
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(&runtime.runtime_generation)
    .bind(&runtime.provider_epoch)
    .bind(
        i64::try_from(MAX_AGENT_PENDING_REQUESTS_V1 + 1)
            .map_err(|_| storage("pending_request_limit", "pending limit is outside i64"))?,
    )
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_pending_requests", error))?;
    if rows.len() > MAX_AGENT_PENDING_REQUESTS_V1 {
        return Err(storage(
            "corrupt_agent_pending_requests",
            "stored pending-request count exceeds its bound",
        ));
    }
    rows.into_iter().map(|row| pending_from_row(&row)).collect()
}

async fn pending_with_state_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    request_id: &AgentInteractionRequestIdV1,
) -> Result<Option<(AgentPendingRequestV1, String, Option<Value>)>, DomainStoreErrorV1> {
    let row = sqlx::query(
        r#"
        SELECT interaction_session_id, request_id, runtime_generation, provider_epoch,
               kind, turn_id, client_message_id, payload_json, state, outcome_json,
               created_at_ms, updated_at_ms
        FROM agent_pending_requests
        WHERE interaction_session_id = ?1 AND request_id = ?2
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(request_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_pending_request", error))?;
    row.map(|row| {
        let request = pending_from_row(&row)?;
        let state = row
            .try_get("state")
            .map_err(|error| corrupt_row("agent_pending_requests", error))?;
        let outcome = row
            .try_get::<Option<String>, _>("outcome_json")
            .map_err(|error| corrupt_row("agent_pending_requests", error))?
            .map(|source| decode("agent_pending_outcome", &source))
            .transpose()?;
        Ok((request, state, outcome))
    })
    .transpose()
}

/// Only Codex says when it asked; the other providers' requests are stored
/// with 0. One of those began when its row was written, which its last
/// update still says while it is open (#4149).
fn pending_from_row(
    row: &sqlx::sqlite::SqliteRow,
) -> Result<AgentPendingRequestV1, DomainStoreErrorV1> {
    let at = |column| {
        row.try_get::<i64, _>(column)
            .map_err(|error| corrupt_row("agent_pending_requests", error))
    };
    let created_at_ms = match at("created_at_ms")? {
        0 => at("updated_at_ms")?,
        created_at_ms => created_at_ms,
    };
    let payload_source: String = row
        .try_get("payload_json")
        .map_err(|error| corrupt_row("agent_pending_requests", error))?;
    let record = AgentPendingRequestV1 {
        interaction_session_id: parse_id(
            "agent_pending_requests.interaction_session_id",
            row.try_get("interaction_session_id")
                .map_err(|error| corrupt_row("agent_pending_requests", error))?,
            AgentInteractionSessionIdV1::new,
        )?,
        runtime: AgentProviderRuntimeFenceV1 {
            runtime_generation: row
                .try_get("runtime_generation")
                .map_err(|error| corrupt_row("agent_pending_requests", error))?,
            provider_epoch: row
                .try_get("provider_epoch")
                .map_err(|error| corrupt_row("agent_pending_requests", error))?,
        },
        request: AgentPendingRequestDraftV1 {
            request_id: parse_id(
                "agent_pending_requests.request_id",
                row.try_get("request_id")
                    .map_err(|error| corrupt_row("agent_pending_requests", error))?,
                AgentInteractionRequestIdV1::new,
            )?,
            kind: parse_pending_kind(
                &row.try_get::<String, _>("kind")
                    .map_err(|error| corrupt_row("agent_pending_requests", error))?,
            )?,
            turn_id: parse_optional_id(
                "agent_pending_requests.turn_id",
                row.try_get("turn_id")
                    .map_err(|error| corrupt_row("agent_pending_requests", error))?,
                AgentTurnIdV1::new,
            )?,
            client_message_id: parse_id(
                "agent_pending_requests.client_message_id",
                row.try_get("client_message_id")
                    .map_err(|error| corrupt_row("agent_pending_requests", error))?,
                AgentClientMessageIdV1::new,
            )?,
            payload: decode("agent_pending_request_payload", &payload_source)?,
            created_at_ms,
        },
    };
    record
        .runtime
        .validate()
        .map_err(|error| storage("corrupt_agent_pending_request", error.to_string()))?;
    record
        .request
        .validate()
        .map_err(|error| storage("corrupt_agent_pending_request", error.to_string()))?;
    Ok(record)
}

pub(crate) fn timeline_row_from_row(
    row: sqlx::sqlite::SqliteRow,
) -> Result<AgentTimelineRowV1, DomainStoreErrorV1> {
    let body_source: String = row
        .try_get("body_json")
        .map_err(|error| corrupt_row("agent_timeline_rows", error))?;
    let mut body: AgentTimelineItemBodyV1 = decode("agent_timeline_item", &body_source)?;
    body.normalize_legacy_tool_name();
    let record = AgentTimelineRowV1 {
        cursor: AgentTimelineCursorV1 {
            epoch: parse_id(
                "agent_timeline_rows.timeline_epoch",
                row.try_get("timeline_epoch")
                    .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
                AgentTimelineEpochV1::new,
            )?,
            sequence: row
                .try_get("sequence")
                .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
        },
        item: AgentTimelineItemDraftV1 {
            item_id: parse_id(
                "agent_timeline_rows.item_id",
                row.try_get("item_id")
                    .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
                AgentTimelineItemIdV1::new,
            )?,
            turn_id: parse_optional_id(
                "agent_timeline_rows.turn_id",
                row.try_get("turn_id")
                    .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
                AgentTurnIdV1::new,
            )?,
            client_message_id: parse_optional_id(
                "agent_timeline_rows.client_message_id",
                row.try_get("client_message_id")
                    .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
                AgentClientMessageIdV1::new,
            )?,
            provider_message_id: parse_optional_id(
                "agent_timeline_rows.provider_message_id",
                row.try_get("provider_message_id")
                    .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
                AgentProviderMessageIdV1::new,
            )?,
            body,
            created_at_ms: row
                .try_get("created_at_ms")
                .map_err(|error| corrupt_row("agent_timeline_rows", error))?,
        },
    };
    record
        .cursor
        .validate()
        .map_err(|error| storage("corrupt_agent_timeline_row", error.to_string()))?;
    record
        .item
        .validate()
        .map_err(|error| storage("corrupt_agent_timeline_row", error.to_string()))?;
    Ok(record)
}

fn live_text_from_row(
    row: sqlx::sqlite::SqliteRow,
) -> Result<AgentTimelineLiveTextV1, DomainStoreErrorV1> {
    let record = AgentTimelineLiveTextV1 {
        stream_id: parse_id(
            "agent_timeline_live_text.stream_id",
            row.try_get("stream_id")
                .map_err(|error| corrupt_row("agent_timeline_live_text", error))?,
            AgentTimelineStreamIdV1::new,
        )?,
        item_id: parse_id(
            "agent_timeline_live_text.item_id",
            row.try_get("item_id")
                .map_err(|error| corrupt_row("agent_timeline_live_text", error))?,
            AgentTimelineItemIdV1::new,
        )?,
        kind: parse_text_kind(
            &row.try_get::<String, _>("kind")
                .map_err(|error| corrupt_row("agent_timeline_live_text", error))?,
        )?,
        text: row
            .try_get("text_value")
            .map_err(|error| corrupt_row("agent_timeline_live_text", error))?,
        turn_id: parse_optional_id(
            "agent_timeline_live_text.turn_id",
            row.try_get("turn_id")
                .map_err(|error| corrupt_row("agent_timeline_live_text", error))?,
            AgentTurnIdV1::new,
        )?,
        client_message_id: parse_optional_id(
            "agent_timeline_live_text.client_message_id",
            row.try_get("client_message_id")
                .map_err(|error| corrupt_row("agent_timeline_live_text", error))?,
            AgentClientMessageIdV1::new,
        )?,
        provider_message_id: parse_id(
            "agent_timeline_live_text.provider_message_id",
            row.try_get("provider_message_id")
                .map_err(|error| corrupt_row("agent_timeline_live_text", error))?,
            AgentProviderMessageIdV1::new,
        )?,
        updated_at_ms: row
            .try_get("updated_at_ms")
            .map_err(|error| corrupt_row("agent_timeline_live_text", error))?,
    };
    if record.text.len() > MAX_AGENT_TIMELINE_TEXT_BYTES_V1 || record.updated_at_ms < 0 {
        return Err(storage(
            "corrupt_agent_timeline_live_text",
            "stored live text exceeds its bounds",
        ));
    }
    Ok(record)
}

pub(crate) async fn turn_effect_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    client_message_id: &AgentClientMessageIdV1,
) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
    read_turn_effect_on(connection, interaction_session_id, client_message_id, false).await
}

impl crate::SqliteDomainStore {
    /// Work may wait for this backend's replies only. Keep the durable
    /// claim intact for recovery and read its owner with the effect.
    pub async fn agent_delivery_effect(
        &self,
        session: &AgentInteractionSessionIdV1,
        message: &AgentClientMessageIdV1,
    ) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_agent_delivery_effect", error))?;
        read_turn_effect_on(&mut connection, session, message, true).await
    }
}

async fn read_turn_effect_on(
    connection: &mut SqliteConnection,
    interaction_session_id: &AgentInteractionSessionIdV1,
    client_message_id: &AgentClientMessageIdV1,
    for_delivery: bool,
) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
    let row = sqlx::query(
        r#"
        SELECT intent_json, state,
               CASE WHEN state = 'prepared' THEN json_extract(provider_receipt_json, '$.owner') IS ?3 END AS owned,
               CASE WHEN state != 'prepared' THEN provider_receipt_json END AS provider_receipt_json,
               timeline_sequence, updated_at_ms
        FROM agent_turn_effects
        WHERE interaction_session_id = ?1 AND client_message_id = ?2
        "#,
    )
    .bind(interaction_session_id.as_str())
    .bind(client_message_id.as_str())
    .bind(*OWNER)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_turn_effect", error))?;
    let Some(row) = row else { return Ok(None) };
    let intent_source: String = row
        .try_get("intent_json")
        .map_err(|error| corrupt_row("agent_turn_effects", error))?;
    let intent: AgentStartTurnIntentV1 = decode("agent_turn_intent", &intent_source)?;
    let binding = required_binding(connection, interaction_session_id).await?;
    let provider_receipt = row
        .try_get::<Option<String>, _>("provider_receipt_json")
        .map_err(|error| corrupt_row("agent_turn_effects", error))?
        .map(|source| decode("agent_turn_provider_receipt", &source))
        .transpose()?;
    let mut state = parse_turn_state(
        &row.try_get::<String, _>("state")
            .map_err(|error| corrupt_row("agent_turn_effects", error))?,
    )?;
    if for_delivery
        && state == AgentTurnEffectStateV1::Prepared
        && (!row
            .try_get::<bool, _>("owned")
            .map_err(|error| corrupt_row("agent_turn_effects", error))?
            || intent.runtime != binding.runtime
            || provider_process_ended_on(connection, &binding).await?)
    {
        state = AgentTurnEffectStateV1::Uncertain;
    }
    Ok(Some(AgentTurnEffectReceiptV1 {
        intent,
        state,
        provider_receipt,
        timeline_cursor: AgentTimelineCursorV1 {
            epoch: binding.timeline_epoch,
            sequence: row
                .try_get("timeline_sequence")
                .map_err(|error| corrupt_row("agent_turn_effects", error))?,
        },
        newly_prepared: false,
        updated_at_ms: row
            .try_get("updated_at_ms")
            .map_err(|error| corrupt_row("agent_turn_effects", error))?,
    }))
}

async fn pending_answer_on(
    connection: &mut SqliteConnection,
    idempotency_key: &str,
) -> Result<Option<AgentPendingAnswerReceiptV1>, DomainStoreErrorV1> {
    let row = sqlx::query(
        r#"
        SELECT intent_json, request_json, state, provider_receipt_json, updated_at_ms
        FROM agent_pending_answer_effects WHERE idempotency_key = ?1
        "#,
    )
    .bind(idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_agent_pending_answer", error))?;
    row.map(|row| {
        let intent_source: String = row
            .try_get("intent_json")
            .map_err(|error| corrupt_row("agent_pending_answer_effects", error))?;
        let request_source: String = row
            .try_get("request_json")
            .map_err(|error| corrupt_row("agent_pending_answer_effects", error))?;
        let provider_receipt = row
            .try_get::<Option<String>, _>("provider_receipt_json")
            .map_err(|error| corrupt_row("agent_pending_answer_effects", error))?
            .map(|source| decode("agent_pending_answer_provider_receipt", &source))
            .transpose()?;
        Ok(AgentPendingAnswerReceiptV1 {
            intent: decode("agent_pending_answer_intent", &intent_source)?,
            request: decode("agent_pending_request", &request_source)?,
            state: parse_pending_answer_state(
                &row.try_get::<String, _>("state")
                    .map_err(|error| corrupt_row("agent_pending_answer_effects", error))?,
            )?,
            provider_receipt,
            newly_prepared: false,
            updated_at_ms: row
                .try_get("updated_at_ms")
                .map_err(|error| corrupt_row("agent_pending_answer_effects", error))?,
        })
    })
    .transpose()
}

fn parse_optional_id<T, E>(
    field: &'static str,
    value: Option<String>,
    constructor: impl Fn(String) -> Result<T, E> + Copy,
) -> Result<Option<T>, DomainStoreErrorV1>
where
    E: std::fmt::Display,
{
    value
        .map(|value| parse_id(field, value, constructor))
        .transpose()
}

fn optional_json(
    entity: &'static str,
    value: Option<&Value>,
) -> Result<Option<String>, DomainStoreErrorV1> {
    value.map(|value| encode(entity, value)).transpose()
}

fn text_kind(value: &AgentTimelineTextKindV1) -> &'static str {
    match value {
        AgentTimelineTextKindV1::Assistant => "assistant",
        AgentTimelineTextKindV1::Reasoning => "reasoning",
        AgentTimelineTextKindV1::ToolInput => "tool_input",
    }
}

fn parse_text_kind(value: &str) -> Result<AgentTimelineTextKindV1, DomainStoreErrorV1> {
    match value {
        "assistant" => Ok(AgentTimelineTextKindV1::Assistant),
        "reasoning" => Ok(AgentTimelineTextKindV1::Reasoning),
        "tool_input" => Ok(AgentTimelineTextKindV1::ToolInput),
        _ => Err(storage(
            "corrupt_agent_timeline_live_text",
            format!("unknown live text kind {value:?}"),
        )),
    }
}

fn pending_kind(value: &AgentPendingRequestKindV1) -> &'static str {
    match value {
        AgentPendingRequestKindV1::Permission => "permission",
        AgentPendingRequestKindV1::Question => "question",
    }
}

fn parse_pending_kind(value: &str) -> Result<AgentPendingRequestKindV1, DomainStoreErrorV1> {
    match value {
        "permission" => Ok(AgentPendingRequestKindV1::Permission),
        "question" => Ok(AgentPendingRequestKindV1::Question),
        _ => Err(storage(
            "corrupt_agent_pending_request",
            format!("unknown pending request kind {value:?}"),
        )),
    }
}

fn turn_state(value: &AgentTurnEffectStateV1) -> &'static str {
    match value {
        AgentTurnEffectStateV1::Prepared => "prepared",
        AgentTurnEffectStateV1::Accepted => "accepted",
        AgentTurnEffectStateV1::Failed => "failed",
        AgentTurnEffectStateV1::Uncertain => "uncertain",
    }
}

fn parse_turn_state(value: &str) -> Result<AgentTurnEffectStateV1, DomainStoreErrorV1> {
    match value {
        "prepared" => Ok(AgentTurnEffectStateV1::Prepared),
        "accepted" => Ok(AgentTurnEffectStateV1::Accepted),
        "failed" => Ok(AgentTurnEffectStateV1::Failed),
        "uncertain" => Ok(AgentTurnEffectStateV1::Uncertain),
        _ => Err(storage(
            "corrupt_agent_turn_effect",
            format!("unknown turn effect state {value:?}"),
        )),
    }
}

fn pending_answer_state(value: &AgentPendingAnswerStateV1) -> &'static str {
    match value {
        AgentPendingAnswerStateV1::Prepared => "prepared",
        AgentPendingAnswerStateV1::Succeeded => "succeeded",
        AgentPendingAnswerStateV1::Failed => "failed",
        AgentPendingAnswerStateV1::Uncertain => "uncertain",
    }
}

fn parse_pending_answer_state(
    value: &str,
) -> Result<AgentPendingAnswerStateV1, DomainStoreErrorV1> {
    match value {
        "prepared" => Ok(AgentPendingAnswerStateV1::Prepared),
        "succeeded" => Ok(AgentPendingAnswerStateV1::Succeeded),
        "failed" => Ok(AgentPendingAnswerStateV1::Failed),
        "uncertain" => Ok(AgentPendingAnswerStateV1::Uncertain),
        _ => Err(storage(
            "corrupt_agent_pending_answer",
            format!("unknown pending answer state {value:?}"),
        )),
    }
}

fn same_pending_request(
    left: &AgentPendingRequestDraftV1,
    right: &AgentPendingRequestDraftV1,
) -> bool {
    left.request_id == right.request_id
        && left.kind == right.kind
        && left.turn_id == right.turn_id
        && left.client_message_id == right.client_message_id
        && left.payload == right.payload
}

fn same_interaction_binding(
    left: &AgentInteractionBindingV1,
    right: &AgentInteractionBindingV1,
) -> bool {
    left.schema_version == right.schema_version
        && left.interaction_session_id == right.interaction_session_id
        && left.agent_id == right.agent_id
        && left.provider_id == right.provider_id
        && left.execution_profile == right.execution_profile
        && left.provider_conversation_ref == right.provider_conversation_ref
        && left.runtime == right.runtime
        && left.timeline_epoch == right.timeline_epoch
        && left.binding_revision == right.binding_revision
        && left.history_complete == right.history_complete
}

fn same_start_turn_intent(left: &AgentStartTurnIntentV1, right: &AgentStartTurnIntentV1) -> bool {
    left.schema_version == right.schema_version
        && left.interaction_session_id == right.interaction_session_id
        && left.runtime == right.runtime
        && left.turn_id == right.turn_id
        && left.client_message_id == right.client_message_id
        && left.input == right.input
}

fn same_pending_answer_intent(
    left: &AgentPendingAnswerIntentV1,
    right: &AgentPendingAnswerIntentV1,
) -> bool {
    left.schema_version == right.schema_version
        && left.interaction_session_id == right.interaction_session_id
        && left.runtime == right.runtime
        && left.request_id == right.request_id
        && left.client_message_id == right.client_message_id
        && left.idempotency_key == right.idempotency_key
        && left.answer == right.answer
}
