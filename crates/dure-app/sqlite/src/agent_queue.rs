pub(crate) mod context;
use std::collections::{BTreeMap, BTreeSet};

use dure_app::{
    AgentCancelQueuedTurnV1, AgentClientMessageIdV1, AgentIdV1, AgentInputInspectionV1,
    AgentInputOriginV1, AgentInputReceiptV1, AgentInputWaitV1, AgentInteractionBindingV1,
    AgentInteractionProfileV1, AgentInteractionSessionIdV1, AgentNoticeKindV1,
    AgentPendingRequestKindV1, AgentProviderRuntimeFenceV1, AgentQueueRuntimeRead,
    AgentQueuedInputPageV1, AgentQueuedInputRouteV1, AgentQueuedInputV1, AgentQueuedInputWaitV1,
    AgentQueuedTurnRecordV1, AgentQueuedTurnStateV1, AgentQueuedTurnStore, AgentRuntimeSelectionV1,
    AgentStartTurnIntentV1, AgentTimelineCursorV1, AgentTimelineEpochV1, AgentTimelineItemBodyV1,
    AgentTimelineItemDraftV1, AgentTimelineItemIdV1, AgentTurnEffectReceiptV1,
    AgentTurnEffectStateV1, DomainStoreErrorV1, DomainStoreFuture, ProviderIdV1,
};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection, SqlitePool};

use crate::SqliteDomainStore;
use crate::agent_queued_steer::{Waiting, ended_unread_on, next_for_person_turn_on, next_on};
use crate::agent_runtime_close::EFFECTIVE_CLOSE;
use crate::agent_runtime_transition::{active_transition_on, selection_on};
use crate::agent_timeline::{
    active_turn_for_session, append_item_on, binding_for_agent_on, pending_for_runtime,
    provider_process_ended_on, required_binding, timeline_cursor_on, turn_effect_on,
    validate_current_runtime,
};
use crate::error::{corrupt_identifier, map_sqlx, serialization};

pub(crate) const CREATE_QUEUE: &str = r#"
CREATE TABLE IF NOT EXISTS agent_queued_turns (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    queued_sequence INTEGER NOT NULL CHECK (queued_sequence > 0),
    record_json TEXT NOT NULL,
    state TEXT GENERATED ALWAYS AS (json_extract(record_json, '$.state')) VIRTUAL,
    PRIMARY KEY (interaction_session_id, client_message_id)
)
"#;
pub(crate) const QUEUED_ORDER: &str = "CREATE INDEX IF NOT EXISTS agent_queued_turns_pending \
    ON agent_queued_turns(interaction_session_id, state, queued_sequence)";

// Older backends queued a retry even when the provider may have taken the
// input. Every queue reader excludes those copies, using the same receipt
// classification. The original input and its uncertainty remain visible.
pub(crate) fn not_unconfirmed_fallback_sql(parameter: usize) -> String {
    format!(
        "NOT EXISTS (SELECT 1 FROM agent_turn_effects AS source \
        WHERE source.interaction_session_id = queued.interaction_session_id \
          AND source.client_message_id = substr(queued.client_message_id, 1, length(queued.client_message_id) - 7) \
          AND substr(queued.client_message_id, -7) = '-queued' \
          AND json_extract(source.provider_receipt_json, '$.errorCode') = ?{parameter})"
    )
}

fn turn_inputs_sql() -> String {
    let eligible = not_unconfirmed_fallback_sql(2);
    format!(
        "FROM agent_queued_turns AS queued \
        WHERE queued.interaction_session_id = ?1 AND queued.state = 'queued' \
          AND {eligible}"
    )
}

pub(crate) fn next_input_sql() -> String {
    format!(
        "SELECT queued.record_json {} ORDER BY queued.queued_sequence LIMIT 1",
        turn_inputs_sql()
    )
}

/// What waits in each conversation of ?1, a JSON array of their IDs.
pub(crate) fn input_waits_sql() -> String {
    let eligible = not_unconfirmed_fallback_sql(2);
    format!(
        "SELECT queued.interaction_session_id, COUNT(*), \
            MIN(json_extract(queued.record_json, '$.intent.requestedAtMs')) \
        FROM json_each(?1) AS asked CROSS JOIN agent_queued_turns AS queued \
        WHERE queued.interaction_session_id = asked.value AND queued.state = 'queued' \
          AND {eligible} GROUP BY queued.interaction_session_id"
    )
}

fn encode(record: &AgentQueuedTurnRecordV1) -> Result<String, DomainStoreErrorV1> {
    serde_json::to_string(record).map_err(|error| serialization("queued agent input", error))
}

fn decode(source: &str) -> Result<AgentQueuedTurnRecordV1, DomainStoreErrorV1> {
    serde_json::from_str(source).map_err(|error| serialization("queued agent input", error))
}

fn conflict(id: &AgentClientMessageIdV1, reason: &str) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::IdentityConflict {
        entity: "agent_queued_turn",
        id: id.to_string(),
        reason: reason.into(),
    }
}

/// A requeued input can keep an earlier queue position than its receipt.
pub struct QueuedInputPosition {
    pub requested_at_ms: i64,
    pub queued_sequence: i64,
    pub cursor: AgentTimelineCursorV1,
}

impl SqliteDomainStore {
    /// Read all waiting positions together, including ties across a handover.
    /// Paging by sequence alone can skip inputs from another timeline.
    pub async fn queued_input_positions(
        &self,
        session: &AgentInteractionSessionIdV1,
    ) -> Result<Vec<QueuedInputPosition>, DomainStoreErrorV1> {
        let sql = format!(
            "SELECT json_extract(queued.record_json, '$.intent.requestedAtMs'),
                    queued.queued_sequence,
                    json_extract(queued.record_json, '$.timelineCursor.epoch'),
                    json_extract(queued.record_json, '$.timelineCursor.sequence')
             {} ORDER BY queued.queued_sequence",
            turn_inputs_sql()
        );
        sqlx::query_as::<_, (i64, i64, String, i64)>(sqlx::AssertSqlSafe(sql))
            .bind(session.as_str())
            .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_queued_input_positions", error))?
            .into_iter()
            .map(|(requested_at_ms, queued_sequence, epoch, sequence)| {
                let epoch = AgentTimelineEpochV1::new(epoch)
                    .map_err(|error| corrupt_identifier("queued input epoch", error))?;
                Ok(QueuedInputPosition {
                    requested_at_ms,
                    queued_sequence,
                    cursor: AgentTimelineCursorV1 { epoch, sequence },
                })
            })
            .collect()
    }

    /// A canceled input (including a refused steer's fallback) stays withdrawn
    /// unless an edit is in the queue or has reached a turn. Read only indexed
    /// IDs and states, even when the provider has stopped. Domain IDs cannot
    /// contain GLOB metacharacters.
    pub async fn agent_input_withdrawn(
        &self,
        agent: &AgentIdV1,
        original: &AgentClientMessageIdV1,
    ) -> Result<bool, DomainStoreErrorV1> {
        sqlx::query_scalar(
            r#"
            SELECT EXISTS (
                SELECT 1 FROM agent_interaction_sessions AS session
                JOIN agent_queued_turns AS queued USING (interaction_session_id)
                WHERE session.agent_id = ?1
                  AND (queued.client_message_id = ?2 OR queued.client_message_id GLOB ?3)
                  AND queued.state = 'canceled'
                  AND NOT EXISTS (
                      SELECT 1 FROM agent_queued_turns AS edit
                      WHERE edit.interaction_session_id = session.interaction_session_id
                        AND edit.client_message_id GLOB ?4 AND edit.state = 'queued'
                  )
                  AND NOT EXISTS (
                      SELECT 1 FROM agent_turn_effects AS effect
                      WHERE effect.interaction_session_id = session.interaction_session_id
                        AND effect.client_message_id GLOB ?4
                        AND (effect.state != 'failed' OR json_extract(effect.provider_receipt_json, '$.errorCode') = ?5)
                  )
            )
            "#,
        )
        .bind(agent.as_str())
        .bind(original.as_str())
        .bind(format!(
            "{}*",
            dure_app::refused_steer_queue_id(original.as_str())
        ))
        .bind(format!("{}*", dure_app::edited_input_prefix(original.as_str())))
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agent_input_withdrawal", error))
    }

    /// Whether a provider of the agent took the input, under its own ID, a
    /// second one or an edit's. None when no conversation of the agent ever
    /// had it. A lost acknowledgment is no proof. What its provider took and
    /// ended without reading waits in the queue again, and that wins.
    pub async fn agent_input_taken(
        &self,
        agent: &AgentIdV1,
        original: &AgentClientMessageIdV1,
    ) -> Result<Option<bool>, DomainStoreErrorV1> {
        sqlx::query_scalar(
            r#"
            SELECT MAX(taken) AND NOT MAX(waits) FROM (
                SELECT effect.state = 'accepted'
                       AND json_extract(effect.provider_receipt_json, '$.errorCode') IS NOT ?5 AS taken,
                       0 AS waits
                FROM agent_interaction_sessions AS session
                JOIN agent_turn_effects AS effect USING (interaction_session_id)
                WHERE session.agent_id = ?1
                  AND (effect.client_message_id = ?2
                    OR effect.client_message_id GLOB ?3
                    OR effect.client_message_id GLOB ?4)
                UNION ALL
                SELECT 0, queued.state = 'queued' FROM agent_interaction_sessions AS session
                JOIN agent_queued_turns AS queued USING (interaction_session_id)
                WHERE session.agent_id = ?1
                  AND (queued.client_message_id = ?2
                    OR queued.client_message_id GLOB ?3
                    OR queued.client_message_id GLOB ?4)
            )
            "#,
        )
        .bind(agent.as_str())
        .bind(original.as_str())
        .bind(format!(
            "{}*",
            dure_app::refused_steer_queue_id(original.as_str())
        ))
        .bind(format!("{}*", dure_app::edited_input_prefix(original.as_str())))
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .fetch_one(&self.pool)
        .await
        .map_err(|error| map_sqlx("read_agent_input_taken", error))
    }

    /// The same snapshot as a tail read when reattaching a per-turn client.
    /// A crash can leave just a prepared effect, with no confirmed start to
    /// find in the timeline. Report its words with the loss of contact once.
    pub async fn interrupted_turn(
        &self,
        binding: &AgentInteractionBindingV1,
    ) -> Result<
        Option<(
            dure_app::AgentTimelineActiveTurnV1,
            Option<AgentTimelineItemBodyV1>,
        )>,
        DomainStoreErrorV1,
    > {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| map_sqlx("read_interrupted_turn", e))?;
        let session = &binding.interaction_session_id;
        let binding = validate_current_runtime(&mut tx, session, &binding.runtime).await?;
        let pending: Option<String> = sqlx::query_scalar(
            "SELECT intent_json FROM agent_turn_effects AS effect \
             WHERE interaction_session_id = ?1 AND runtime_generation = ?2 AND provider_epoch = ?3 \
               AND state = 'prepared' \
               AND json_extract(effect.provider_receipt_json, '$.batchPrimary') IS NULL \
               AND NOT EXISTS (SELECT 1 FROM agent_timeline_rows AS row \
                 WHERE row.interaction_session_id = ?1 AND row.timeline_epoch = ?4 \
                   AND row.sequence >= effect.timeline_sequence AND row.client_message_id = effect.client_message_id \
                   AND row.body_type IN ('message', 'notice', 'goal_continuation')) LIMIT 1",
        )
        .bind(session.as_str())
        .bind(&binding.runtime.runtime_generation)
        .bind(&binding.runtime.provider_epoch)
        .bind(binding.timeline_epoch.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(|e| map_sqlx("read_interrupted_turn",e))?;
        let result = if let Some(json) = pending {
            let intent: AgentStartTurnIntentV1 =
                serde_json::from_str(&json).map_err(|e| serialization("interrupted turn", e))?;
            let notice = crate::remote_message_notices::notice_on(
                &mut tx,
                session,
                &intent.client_message_id,
            )
            .await?;
            let body = input_body(notice, intent.input);
            Some((
                dure_app::AgentTimelineActiveTurnV1 {
                    turn_id: intent.turn_id,
                    client_message_id: intent.client_message_id,
                },
                Some(body),
            ))
        } else {
            active_turn_for_session(&mut tx, &binding)
                .await?
                .map(|turn| (turn, None))
        };
        tx.commit()
            .await
            .map_err(|e| map_sqlx("read_interrupted_turn", e))?;
        Ok(result)
    }

    /// The effect behind an input, including one taken from the queue.
    /// The queue receipt alone proves admission, not provider acceptance.
    pub async fn agent_input_effect(
        &self,
        session: &AgentInteractionSessionIdV1,
        message: &AgentClientMessageIdV1,
    ) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_agent_input_effect", error))?;
        turn_effect_on(&mut connection, session, message).await
    }
}

pub(crate) async fn receipt_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    message: &AgentClientMessageIdV1,
) -> Result<Option<AgentQueuedTurnRecordV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM agent_queued_turns WHERE interaction_session_id = ?1 AND client_message_id = ?2",
    )
    .bind(session.as_str()).bind(message.as_str())
    .fetch_optional(&mut *connection).await.map_err(|error| map_sqlx("read_queued_turn", error))?
    .map(|source| decode(&source)).transpose()
}

/// How many characters of queued input a page shows.
const PREVIEW_CHARS: usize = 512;

/// How many characters of queued input a page reads to preview it (`substr`
/// counts characters): the instructions Dure writes ahead of a message sent
/// in Work, and the preview after them.
const PREVIEW_SOURCE_CHARS: usize = 4096;

/// The beginning of what `text` says to a person.
fn preview(text: &str) -> String {
    let text = dure_app::without_cut_notice(text);
    let work = dure_app::work_message_preview(&text);
    work.as_deref()
        .unwrap_or(&text)
        .chars()
        .take(PREVIEW_CHARS)
        .collect()
}

pub(crate) async fn pending_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    after_sequence: i64,
) -> Result<AgentQueuedInputPageV1, DomainStoreErrorV1> {
    if after_sequence < 0 {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "afterSequence",
            reason: "must be non-negative".into(),
        });
    }
    let eligible = not_unconfirmed_fallback_sql(4);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT client_message_id, queued_sequence, substr(json_extract(record_json, '$.intent.input'), 1, ?3) AS source \
         FROM agent_queued_turns AS queued WHERE interaction_session_id = ?1 AND state = 'queued' AND queued_sequence > ?2 \
         AND {eligible} ORDER BY queued_sequence LIMIT 65",
    )))
    .bind(session.as_str()).bind(after_sequence).bind(PREVIEW_SOURCE_CHARS as i64)
    .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE).fetch_all(&mut *connection).await
    .map_err(|error| map_sqlx("read_queued_turns", error))?;
    let has_more = rows.len() > 64;
    let notices = crate::child_result_notices::waiting_notices_on(connection, session).await?;
    let from_remote = crate::remote_message_notices::waiting_on(connection, session).await?;
    let mut inputs = rows
        .into_iter()
        .take(64)
        .map(|row| {
            let id: String = row
                .try_get("client_message_id")
                .map_err(|error| map_sqlx("read_queued_turns", error))?;
            let client_message_id = AgentClientMessageIdV1::new(id)
                .map_err(|error| corrupt_identifier("queued input", error))?;
            // Dure's notice says what waits in it now, from its outcomes.
            let (notice, preview) = match notices.get(&client_message_id) {
                Some((notice, text)) => (Some(notice.clone()), preview(text)),
                None => (
                    from_remote.get(&client_message_id).cloned(),
                    preview(
                        row.try_get("source")
                            .map_err(|error| map_sqlx("read_queued_turns", error))?,
                    ),
                ),
            };
            Ok(AgentQueuedInputV1 {
                notice,
                client_message_id,
                sequence: row
                    .try_get("queued_sequence")
                    .map_err(|error| map_sqlx("read_queued_turns", error))?,
                preview,
            })
        })
        .collect::<Result<Vec<_>, DomainStoreErrorV1>>()?;
    for input in &mut inputs {
        if input.notice.is_none()
            && let Some(read) =
                crate::child_result_refused::read_on(connection, session, &input.client_message_id)
                    .await?
            && let Some((notice, text)) = read.notice
        {
            input.notice = Some(notice);
            input.preview = preview(&text);
        }
    }
    let next_after = has_more.then(|| inputs.last().expect("full queue page").sequence);
    Ok(AgentQueuedInputPageV1 {
        interaction_session_id: session.clone(),
        inputs,
        next_after,
    })
}

pub(crate) async fn has_pending_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(next_input_sql()))
        .bind(session.as_str())
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .fetch_optional(&mut *connection)
        .await
        .map(|input| input.is_some())
        .map_err(|error| map_sqlx("read_queued_turns", error))
}

/// Cancels the input still queued for `binding`'s conversation, in its own
/// timeline, so the conversation shows it was not delivered: when a runtime
/// replacement resumes another conversation (a prompt written for one
/// conversation is never sent into another), and when the Agent ends on a
/// runtime that runs no queued input ([`settle_for_selection_on`]).
pub(crate) async fn cancel_pending_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let queued = sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM agent_queued_turns WHERE interaction_session_id = ?1 AND state = 'queued' \
         ORDER BY queued_sequence",
    )
    .bind(binding.interaction_session_id.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("cancel_queued_turns", error))?;
    for source in queued {
        let intent =
            crate::child_result_notices::as_it_reads_on(connection, decode(&source)?.intent)
                .await?;
        let id = intent.client_message_id.as_str();
        sqlx::query(
            "UPDATE pull_request_deliveries SET state='withdrawing'
            WHERE agent_id=?1 AND state='queued' AND input_id=?2",
        )
        .bind(binding.agent_id.as_str())
        .bind(dure_app::refused_steer_original_id(id).unwrap_or(id))
        .execute(&mut *connection)
        .await
        .map_err(|e| map_sqlx("cancel_queued_turns", e))?;
        record_state_on(
            connection,
            binding,
            &intent,
            AgentQueuedTurnStateV1::Canceled,
            at_ms,
        )
        .await?;
    }
    Ok(())
}

/// Withdraws the handover to `binding`'s provider that an unsettled move left
/// unread, when the Agent goes back to `source`, which it moved away from:
/// that provider knows the work. What else waits comes along.
pub(crate) async fn withdraw_handover_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    source: &ProviderIdV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let session = &binding.interaction_session_id;
    for (id, notice) in crate::remote_message_notices::waiting_on(connection, session).await? {
        if notice.from_provider.as_ref() != Some(source)
            || notice.provider.as_ref() != Some(&binding.provider_id)
        {
            continue;
        }
        if let Some(handover) = receipt_on(connection, session, &id).await?
            && handover.state == AgentQueuedTurnStateV1::Queued
        {
            let canceled = AgentQueuedTurnStateV1::Canceled;
            record_state_on(connection, binding, &handover.intent, canceled, at_ms).await?;
        }
    }
    Ok(())
}

/// Whether an Agent on `profile` has a chat runtime to start the input
/// queued in its conversation. A terminal has none.
const fn runs_queued_input(profile: AgentInteractionProfileV1) -> bool {
    match profile {
        AgentInteractionProfileV1::StructuredProtocol => true,
        AgentInteractionProfileV1::NativeCli => false,
    }
}

/// Refuses input for an Agent that ends in a terminal: nothing would ever
/// start it. An Agent ends where its change of runtime takes it, or stays
/// where it is when none is under way. Input already queued when it ends in a
/// terminal is canceled then ([`settle_for_selection_on`]).
async fn ensure_runs_queued_input_on(
    connection: &mut SqliteConnection,
    agent_id: &AgentIdV1,
) -> Result<(), DomainStoreErrorV1> {
    let ends_in = match active_transition_on(connection, agent_id).await? {
        Some(transition) => Some(transition.intent.target_interaction_profile),
        None => selection_on(connection, agent_id)
            .await?
            .map(|selection| selection.interaction_profile),
    };
    if ends_in.is_none_or(runs_queued_input) {
        return Ok(());
    }
    Err(DomainStoreErrorV1::Unavailable {
        entity: "agent_conversation",
        id: agent_id.to_string(),
        reason: "the Agent is in a terminal or is switching to one".into(),
    })
}

/// Settles the queue of an Agent whose change of runtime ended on `selection`
/// at `at_ms`: a new one, or the one it had when the change kept its source.
/// On a runtime that runs no queued input, the input still waiting in its
/// conversation is canceled there instead of waiting forever.
pub(crate) async fn settle_for_selection_on(
    connection: &mut SqliteConnection,
    selection: &AgentRuntimeSelectionV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    if runs_queued_input(selection.interaction_profile) {
        return Ok(());
    }
    match binding_for_agent_on(connection, &selection.agent_id).await? {
        Some(binding) => cancel_pending_on(connection, &binding, at_ms).await,
        None => Ok(()),
    }
}

/// Whether `binding` runs on another provider than the Agent's unsettled
/// change of runtime began on: that provider knows nothing of the work until
/// it has the handover, which waits first in the queue when the move commits
/// (#2857). It holds too while a change back to the first provider is under
/// way.
pub(crate) async fn awaits_handover_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<bool, DomainStoreErrorV1> {
    let moving = active_transition_on(connection, &binding.agent_id).await?;
    Ok(moving.is_some_and(|moving| moving.intent.source.provider_id != binding.provider_id))
}

pub(crate) enum DirectInput {
    Start,
    Steer(Option<AgentInputOriginV1>),
}

/// What a new client input waits behind: a start behind anything queued, the
/// person's steer behind the person's input, and what was sent to the agent
/// behind the person's input and what was sent before it, as the drain takes
/// them (#4189). Neither steer waits for the backend's own deliveries.
/// None goes before the handover of a move to another provider
/// ([`awaits_handover_on`]). Replays always return the original effect.
pub(crate) async fn ensure_direct_input_order_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
    delivery: DirectInput,
) -> Result<(), DomainStoreErrorV1> {
    let session = &intent.interaction_session_id;
    let binding = required_binding(connection, session).await?;
    let waiting = context::held(connection, session, true).await?
        || awaits_handover_on(connection, &binding).await?
        || match delivery {
            DirectInput::Start => has_pending_on(connection, session).await?,
            DirectInput::Steer(Some(AgentInputOriginV1::Person)) => next_on(
                connection,
                session,
                &intent.runtime,
                &intent.turn_id,
                Some(intent.requested_at_ms),
                Waiting::Person,
            )
            .await?
            .is_some(),
            DirectInput::Steer(None) => next_for_person_turn_on(
                connection,
                session,
                &intent.runtime,
                &intent.turn_id,
                Some(intent.requested_at_ms),
            )
            .await?
            .is_some(),
        };
    if waiting
        && turn_effect_on(connection, session, &intent.client_message_id)
            .await?
            .is_none()
    {
        return Err(conflict(
            &intent.client_message_id,
            "earlier input is waiting in the conversation queue",
        ));
    }
    Ok(())
}

pub(crate) async fn original_effect_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
) -> Result<Option<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
    let Some(original) = dure_app::refused_steer_original_id(intent.client_message_id.as_str())
        .and_then(|id| AgentClientMessageIdV1::new(id).ok())
    else {
        return Ok(None);
    };
    turn_effect_on(connection, &intent.interaction_session_id, &original).await
}

pub(crate) async fn ensure_not_queued_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
) -> Result<(), DomainStoreErrorV1> {
    if receipt_on(
        connection,
        &intent.interaction_session_id,
        &intent.client_message_id,
    )
    .await?
    .is_some_and(|record| record.state != AgentQueuedTurnStateV1::Dispatched)
    {
        return Err(conflict(
            &intent.client_message_id,
            "queued input must be claimed before execution",
        ));
    }
    Ok(())
}

pub(crate) async fn record_state_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    state: AgentQueuedTurnStateV1,
    at_ms: i64,
) -> Result<AgentQueuedTurnRecordV1, DomainStoreErrorV1> {
    record_on(connection, binding, intent, state, at_ms, None).await
}

/// Queues `intent` at `place`, the sequence at which the conversation
/// admitted its input before, in place of the queue's end: input the
/// conversation gives again keeps its turn ahead of what was queued behind
/// it (#3633).
pub(crate) async fn queue_at_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    place: i64,
    at_ms: i64,
) -> Result<AgentQueuedTurnRecordV1, DomainStoreErrorV1> {
    let queued = AgentQueuedTurnStateV1::Queued;
    record_on(connection, binding, intent, queued, at_ms, Some(place)).await
}

/// The place before every input that waits, or `None` when nothing does.
async fn place_before_all_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    let first: Option<i64> = sqlx::query_scalar(
        "SELECT MIN(queued_sequence) FROM agent_queued_turns \
         WHERE interaction_session_id = ?1 AND state = 'queued'",
    )
    .bind(session.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("first_queued_input", error))?;
    // A conversation's first rows start its session: no input is at 1.
    Ok(first.map(|place| (place - 1).max(1)))
}

/// Records `state` of `intent`'s input in the queue and in the timeline. New
/// input takes `place` in the queue's order, or its end; input the queue
/// holds keeps the place it has.
async fn record_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    state: AgentQueuedTurnStateV1,
    at_ms: i64,
    place: Option<i64>,
) -> Result<AgentQueuedTurnRecordV1, DomainStoreErrorV1> {
    let token = match state {
        AgentQueuedTurnStateV1::Queued => "queued",
        AgentQueuedTurnStateV1::Dispatched => "dispatched",
        AgentQueuedTurnStateV1::Canceled => {
            // Neither a withdrawal nor a switch to a terminal can undo a
            // cloud handoff. Keep the unknown outcome, but never rediscover
            // this reservation as a live start after reattachment.
            sqlx::query(
                "UPDATE agent_turn_effects SET state = 'uncertain', provider_receipt_json = NULL, \
                 updated_at_ms = MAX(updated_at_ms, ?3) \
                 WHERE interaction_session_id = ?1 AND client_message_id = ?2 AND state = 'prepared'",
            )
            .bind(intent.interaction_session_id.as_str())
            .bind(intent.client_message_id.as_str())
            .bind(at_ms)
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("cancel_queued_turn", error))?;
            "canceled"
        }
    };
    let identity = format!(
        "{}:{}",
        intent.interaction_session_id, intent.client_message_id
    );
    let base_item_id = format!("input-{token}-{:x}", Sha256::digest(&identity));
    // A fallback copy taken back after host confirmation (`take_back_fallback_on`)
    // leaves its historical timeline row behind. If a later cut turn requeues the
    // same `<id>-queued` ID at a newer timestamp, mint a revision-scoped item ID
    // so `append_item_on` does not collide with the superseded row (#4301).
    let item_id = if dure_app::refused_steer_original_id(intent.client_message_id.as_str())
        .is_some()
        && sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM agent_timeline_rows \
             WHERE interaction_session_id = ?1 AND item_id = ?2 AND created_at_ms != ?3)",
        )
        .bind(intent.interaction_session_id.as_str())
        .bind(&base_item_id)
        .bind(at_ms)
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_queued_input_item", error))?
    {
        format!("{base_item_id}-r{}", binding.binding_revision)
    } else {
        base_item_id
    };
    append_item_on(
        connection,
        binding,
        &AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new(item_id)
                .map_err(|error| corrupt_identifier("queued input identity", error))?,
            turn_id: Some(intent.turn_id.clone()),
            client_message_id: Some(intent.client_message_id.clone()),
            provider_message_id: None,
            body: AgentTimelineItemBodyV1::QueuedInput { state },
            created_at_ms: at_ms,
        },
    )
    .await?;
    let receipt = AgentQueuedTurnRecordV1 {
        intent: intent.clone(),
        state,
        timeline_cursor: timeline_cursor_on(connection, binding).await?,
    };
    sqlx::query(
        "INSERT INTO agent_queued_turns (interaction_session_id, client_message_id, queued_sequence, record_json) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(interaction_session_id, client_message_id) DO UPDATE SET record_json = excluded.record_json",
    ).bind(intent.interaction_session_id.as_str()).bind(intent.client_message_id.as_str())
        .bind(place.unwrap_or(receipt.timeline_cursor.sequence)).bind(encode(&receipt)?)
        .execute(&mut *connection).await.map_err(|error| map_sqlx("record_queued_turn", error))?;
    // Who a link's input is from matters only while it waits: a turn that
    // takes it records its notice, and withdrawn it is gone.
    if state != AgentQueuedTurnStateV1::Queued {
        crate::remote_message_notices::drop_on(
            connection,
            &intent.interaction_session_id,
            &intent.client_message_id,
        )
        .await?;
        crate::agent_sent_inputs::drop_on(connection, intent).await?;
    }
    Ok(receipt)
}

pub(crate) async fn confirm_dispatch_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    at_ms: i64,
) -> Result<AgentTimelineItemBodyV1, DomainStoreErrorV1> {
    let session = &intent.interaction_session_id;
    let id = &intent.client_message_id;
    let notice = if let Some(queued) = receipt_on(connection, session, id).await? {
        let notice = crate::remote_message_notices::notice_on(connection, session, id).await?;
        record_state_on(
            connection,
            binding,
            &queued.intent,
            AgentQueuedTurnStateV1::Dispatched,
            at_ms,
        )
        .await?;
        notice
    } else {
        None
    };
    Ok(input_body(notice, intent.input.clone()))
}

pub(crate) fn input_body(
    notice: Option<dure_app::AgentNoticeV1>,
    markdown: String,
) -> AgentTimelineItemBodyV1 {
    match notice.filter(|n| n.kind != AgentNoticeKindV1::Unknown) {
        Some(notice) => AgentTimelineItemBodyV1::Notice { notice, markdown },
        None => AgentTimelineItemBodyV1::Message {
            role: dure_app::AgentTimelineMessageRoleV1::User,
            markdown,
        },
    }
}

pub(crate) fn with_possible_duplicate_note_for_body(
    notice: Option<&dure_app::AgentNoticeV1>,
    text: &str,
) -> String {
    let noted = dure_app::with_possible_duplicate_note(text);
    if noted != text
        && input_body(notice.cloned(), noted.clone())
            .validate()
            .is_ok()
    {
        noted
    } else {
        text.to_owned()
    }
}

/// The decision is read-only. Only the writer may settle reservations left
/// by a replaced runtime and claim the first input after them.
enum QueueStart {
    Blocked(Option<AgentInputWaitV1>),
    Open {
        unanswered: Vec<AgentStartTurnIntentV1>,
        next: Option<AgentStartTurnIntentV1>,
    },
}

async fn queue_start_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    quiet: Option<&dure_app::AgentTimelineActiveTurnV1>,
) -> Result<QueueStart, DomainStoreErrorV1> {
    let session = &binding.interaction_session_id;
    // The oldest request tells a person what they can resolve, even
    // during a turn. Either gate holds the entire queue.
    if let Some(pending) = pending_for_runtime(connection, session, &binding.runtime)
        .await?
        .first()
    {
        return Ok(QueueStart::Blocked(Some(match pending.request.kind {
            AgentPendingRequestKindV1::Question => AgentInputWaitV1::Question,
            AgentPendingRequestKindV1::Permission => AgentInputWaitV1::Permission,
        })));
    }
    let active = active_turn_for_session(connection, binding).await?;
    if active.as_ref() != quiet {
        return Ok(QueueStart::Blocked(active.map(|_| AgentInputWaitV1::Turn)));
    }
    if provider_process_ended_on(connection, binding).await? {
        return Ok(QueueStart::Blocked(None));
    }
    let mut unanswered = Vec::new();
    let next = loop {
        let source: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "{} OFFSET ?3",
            next_input_sql()
        )))
        .bind(session.as_str())
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .bind(unanswered.len() as i64)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("claim_queued_turn", error))?;
        let Some(source) = source else {
            break None;
        };
        let queued = decode(&source)?.intent;
        let Some(effect) = turn_effect_on(connection, session, &queued.client_message_id).await?
        else {
            break Some(queued);
        };
        if effect.state == AgentTurnEffectStateV1::Prepared
            && effect.intent.runtime == binding.runtime
        {
            break None;
        }
        unanswered.push(effect.intent);
    };
    Ok(QueueStart::Open { unanswered, next })
}

/// The handover of a move that left the Agent at rest, when it is what the
/// queue would start next.
async fn next_resting_handover_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<(AgentStartTurnIntentV1, dure_app::AgentNoticeV1)>, DomainStoreErrorV1> {
    let QueueStart::Open {
        next: Some(next), ..
    } = queue_start_on(connection, binding, None).await?
    else {
        return Ok(None);
    };
    let session = &binding.interaction_session_id;
    let id = &next.client_message_id;
    let notice = crate::remote_message_notices::notice_on(connection, session, id).await?;
    Ok(notice
        .filter(dure_app::AgentNoticeV1::hands_over_at_rest)
        .map(|notice| (next, notice)))
}

/// The handovers in this timeline, newest first and each once, which no
/// provider read ahead of `input`: of a move that left the Agent at rest, and
/// one whose own turn was refused or ended unread. None where `input` is a
/// command ([`provider_command`]), and none that `input` or a newer one holds:
/// a handover given again has a note ahead of it, and one of a later move holds
/// the one before.
pub(crate) async fn unread_handovers(
    pool: &SqlitePool,
    session: &AgentInteractionSessionIdV1,
    input: &str,
) -> Result<Vec<String>, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("read_unread_handovers", error))?;
    let binding = required_binding(&mut connection, session).await?;
    if provider_command(binding.provider_id.as_str(), input) {
        return Ok(Vec::new());
    }
    let read = newest_read_turn_on(&mut connection, &binding).await?;
    let rows: Vec<(i64, String, String, Option<String>)> = sqlx::query_as(HANDOVERS)
        .bind(session.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(read.as_ref().map_or(0, |(started, _)| *started))
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_unread_handovers", error))?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let moves: Vec<(i64, &str)> = rows
        .iter()
        .map(|(sequence, provider, ..)| (*sequence, provider.as_str()))
        .collect();
    let oldest = moves.last().map_or(0, |(sequence, _)| *sequence);
    // A turn ran on the provider of its own time.
    let command = |started: i64, input: &str| {
        let ran_on = moves.iter().find(|(moved, _)| *moved < started);
        ran_on.is_some_and(|(_, provider)| provider_command(provider, input))
    };
    let later = read_turn_on(&mut connection, &binding, oldest, command).await?;
    // A turn's start stands before the handover it was given itself.
    let was_read = |at: i64, given: Option<&str>| {
        let turns = [&read, &later].into_iter().flatten();
        turns
            .into_iter()
            .any(|(started, message)| at < *started || given == Some(message.as_str()))
    };
    let mut unread = Vec::new();
    for (_, _, row, _) in rows
        .iter()
        .take_while(|(at, _, _, given)| !was_read(*at, given.as_deref()))
    {
        if let AgentTimelineItemBodyV1::Notice { markdown, .. } =
            serde_json::from_str(row).map_err(|error| serialization("handover", error))?
            && !input.contains(&markdown)
            && !unread.iter().any(|told: &String| told.contains(&markdown))
        {
            unread.push(markdown);
        }
    }
    Ok(unread)
}

/// The handovers after ?3, newest first, each with the provider the Agent
/// moved to, but one whose own turn is being started: that one is on its way.
/// No index holds them, so ?3 keeps a long conversation from being read whole.
pub(crate) const HANDOVERS: &str = "\
    SELECT sequence, json_extract(body_json, '$.notice.provider'), body_json, \
      client_message_id \
    FROM agent_timeline_rows AS handover \
    WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence > ?3 \
      AND body_type = 'notice' \
      AND json_extract(body_json, '$.notice.fromProvider') IS NOT NULL \
      AND (turn_id IS NULL OR NOT EXISTS ( \
        SELECT 1 FROM agent_turn_effects AS effect \
        WHERE effect.interaction_session_id = handover.interaction_session_id \
          AND effect.client_message_id = handover.client_message_id \
          AND effect.state = 'prepared')) \
    ORDER BY sequence DESC";

/// The newest turn between ?3 and ?4 that a provider accepted.
pub(crate) const ACCEPTED_START: &str = "\
    SELECT started.sequence, started.client_message_id \
    FROM agent_timeline_rows AS started INDEXED BY agent_timeline_rows_lifecycle \
    CROSS JOIN agent_turn_effects AS effect \
      ON effect.interaction_session_id = started.interaction_session_id \
     AND effect.client_message_id = started.client_message_id \
    WHERE started.interaction_session_id = ?1 AND started.timeline_epoch = ?2 \
      AND started.body_type = 'lifecycle' AND started.lifecycle_state = 'turn_started' \
      AND started.sequence > ?3 AND started.sequence < ?4 \
      AND effect.state = 'accepted' \
    ORDER BY started.sequence DESC LIMIT 1";

/// Where the newest turn after `since` began that a provider accepted and
/// read, and its message. A turn doesn't count whose provider's process ended
/// without reading its message, whatever became of that message since, nor
/// one whose message `command` takes, by where it stands and its text: that
/// one was given no handover.
async fn read_turn_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    since: i64,
    command: impl Fn(i64, &str) -> bool,
) -> Result<Option<(i64, AgentClientMessageIdV1)>, DomainStoreErrorV1> {
    let session = &binding.interaction_session_id;
    let mut started = accepted_start_on(connection, binding, since, i64::MAX).await?;
    while let Some((mut sequence, message)) = started {
        // Dure and the provider may each write the start of one turn, which
        // began at the first.
        let older = loop {
            let older = accepted_start_on(connection, binding, since, sequence).await?;
            match older {
                Some((first, same)) if same == message => sequence = first,
                older => break older,
            }
        };
        let commanded = turn_effect_on(connection, session, &message)
            .await?
            .is_some_and(|effect| command(sequence, &effect.intent.input));
        if !commanded && !ended_unread_on(connection, binding, sequence, &message).await? {
            return Ok(Some((sequence, message)));
        }
        started = older;
    }
    Ok(None)
}

async fn accepted_start_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    since: i64,
    before: i64,
) -> Result<Option<(i64, AgentClientMessageIdV1)>, DomainStoreErrorV1> {
    let started: Option<(i64, String)> = sqlx::query_as(ACCEPTED_START)
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(since)
        .bind(before)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_unread_handovers", error))?;
    let Some((sequence, message)) = started else {
        return Ok(None);
    };
    let message = AgentClientMessageIdV1::new(message)
        .map_err(|error| corrupt_identifier("client_message_id", error))?;
    Ok(Some((sequence, message)))
}

/// A turn whose provider had read every handover before it: what is looked for
/// stands after it. A message like a command doesn't count
/// here whatever provider it went to, which only looks further back.
async fn newest_read_turn_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<(i64, AgentClientMessageIdV1)>, DomainStoreErrorV1> {
    read_turn_on(connection, binding, 0, |_, input| input.starts_with('/')).await
}

/// Whether `input` is a command of the provider's own, such as `/review`.
/// Claude Code knows one only at the very start of what it is given.
fn provider_command(provider: &str, input: &str) -> bool {
    let name = input
        .strip_prefix('/')
        .and_then(|rest| rest.split(char::is_whitespace).next());
    // A path is none.
    provider == "claude" && name.is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

fn earlier(count: i64) -> Option<AgentInputWaitV1> {
    (count > 0).then_some(AgentInputWaitV1::Earlier { count })
}

async fn input_wait_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    input: &AgentInputReceiptV1,
    runtime: &AgentQueueRuntimeRead<'_>,
) -> Result<Option<AgentInputWaitV1>, DomainStoreErrorV1> {
    let Some(runtime) = runtime(binding) else {
        return Ok(None);
    };
    let id = &input.intent().client_message_id;
    let sequence = match input {
        AgentInputReceiptV1::Queued { receipt } => match receipt.state {
            AgentQueuedTurnStateV1::Canceled => return Ok(None),
            AgentQueuedTurnStateV1::Queued => {
                return queued_wait_on(connection, binding, id, runtime).await;
            }
            AgentQueuedTurnStateV1::Dispatched => receipt.timeline_cursor.sequence,
        },
        AgentInputReceiptV1::Turn { receipt } => {
            if receipt.state == AgentTurnEffectStateV1::Failed {
                return Ok(None);
            }
            receipt.timeline_cursor.sequence
        }
    };
    let Some(active) = active_turn_for_session(connection, binding).await? else {
        return Ok(None);
    };
    let rows = input_prompt_rows_on(connection, binding, id, sequence).await?;
    Ok(dure_app::waiting_prompts(&rows, Some(&active))
        .contains(id)
        .then_some(AgentInputWaitV1::NotTakenUp))
}

impl SqliteDomainStore {
    /// The prompt and its take-up evidence can precede the newest page.
    /// They survive a runtime disconnect, even when no live queue can wait.
    pub async fn input_prompt_rows(
        &self,
        binding: &AgentInteractionBindingV1,
        id: &AgentClientMessageIdV1,
        sequence: i64,
    ) -> Result<Vec<dure_app::AgentTimelineRowV1>, DomainStoreErrorV1> {
        input_prompt_rows_on(&self.pool, binding, id, sequence).await
    }
}

async fn input_prompt_rows_on<'a>(
    connection: impl sqlx::Executor<'a, Database = sqlx::Sqlite>,
    binding: &AgentInteractionBindingV1,
    id: &AgentClientMessageIdV1,
    sequence: i64,
) -> Result<Vec<dure_app::AgentTimelineRowV1>, DomainStoreErrorV1> {
    // Read just this prompt from its handoff through the tail, even if
    // its steer row is no longer on the newest page. Evidence can omit
    // the turn ID.
    sqlx::query(
        "SELECT timeline_epoch, sequence, item_id, turn_id, client_message_id, \
         provider_message_id, body_json, created_at_ms FROM agent_timeline_rows \
         WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence >= ?3 \
           AND client_message_id = ?4 AND (body_type IN ('message', 'notice') OR \
           (body_type = 'provider_evidence' AND json_extract(body_json, '$.kind') = ?5)) \
         ORDER BY sequence",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(sequence)
    .bind(id.as_str())
    .bind(dure_app::AGENT_PROMPT_STATE_EVIDENCE_KIND_V1)
    .fetch_all(connection)
    .await
    .map_err(|error| map_sqlx("read_input_prompt_state", error))?
    .into_iter()
    .map(crate::agent_timeline::timeline_row_from_row)
    .collect()
}

async fn queued_wait_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    id: &AgentClientMessageIdV1,
    runtime: dure_app::AgentQueueRuntimeV1,
) -> Result<Option<AgentInputWaitV1>, DomainStoreErrorV1> {
    if runtime.steers
        && let Some(steer) =
            crate::agent_queued_steer::candidate_on(connection, binding, None).await?
        && let Some(position) = steer.position_on(connection, id).await?
    {
        return Ok(earlier(position));
    }
    match queue_start_on(connection, binding, runtime.quiet.as_ref()).await? {
        QueueStart::Blocked(wait) => Ok(wait),
        QueueStart::Open { unanswered, next } => {
            if next.is_some_and(|intent| intent.client_message_id == *id) {
                return Ok(None);
            }
            let sql = format!(
                "SELECT COUNT(*) {} AND queued_sequence < (SELECT queued_sequence \
                 FROM agent_queued_turns WHERE interaction_session_id = ?1 AND client_message_id = ?3)",
                turn_inputs_sql()
            );
            let ahead: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
                .bind(binding.interaction_session_id.as_str())
                .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                .bind(id.as_str())
                .fetch_one(connection)
                .await
                .map_err(|error| map_sqlx("read_queued_turn_position", error))?;
            Ok(earlier(ahead - unanswered.len() as i64))
        }
    }
}

impl AgentQueuedTurnStore for SqliteDomainStore {
    fn next_queued_steer_retry_at_ms<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
    ) -> DomainStoreFuture<'a, Option<i64>> {
        Box::pin(crate::agent_queued_steer::next_retry_at_ms(
            &self.pool, session, runtime,
        ))
    }

    fn claim_queued_agent_steer<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        dispatched_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<dure_app::AgentQueuedSteerV1>> {
        Box::pin(crate::agent_queued_steer::prepare(
            &self.pool,
            session,
            runtime,
            dispatched_at_ms,
        ))
    }

    fn inspect_agent_input_with_wait<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        message: &'a AgentClientMessageIdV1,
        runtime: Option<&'a AgentQueueRuntimeRead<'a>>,
    ) -> DomainStoreFuture<'a, AgentInputInspectionV1> {
        Box::pin(async move {
            let mut tx = self
                .pool
                .begin()
                .await
                .map_err(|error| map_sqlx("inspect_agent_input", error))?;
            let binding = required_binding(&mut tx, session).await?;
            let mut effect = turn_effect_on(&mut tx, session, message).await?;
            // A refused start keeps its first ID as a receipt. All senders
            // follow the one waiting copy, including on replay or withdrawal.
            let fallback;
            let message = if effect.as_ref().is_some_and(|r| {
                r.provider_receipt
                    .as_ref()
                    .is_some_and(|v| v["errorCode"] == "cloud_thread_busy")
            }) {
                fallback =
                    AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(message.as_str()))
                        .map_err(|error| corrupt_identifier("busy input", error))?;
                effect = turn_effect_on(&mut tx, session, &fallback).await?;
                &fallback
            } else {
                message
            };
            let receipt = if let Some(mut receipt) = receipt_on(&mut tx, session, message).await? {
                // Dure's notice that waits says what waits in it now.
                if receipt.state == AgentQueuedTurnStateV1::Queued {
                    receipt.intent =
                        crate::child_result_notices::as_it_reads_on(&mut tx, receipt.intent)
                            .await?;
                } else if let Some(effect) = effect {
                    // Withdrawal stops the queue, but cannot undo a handoff
                    // the provider may already have accepted. Expose the
                    // same unanswered attempt as after dispatch.
                    // A prepared queue reservation recovered on reattachment
                    // precedes dispatch. Ordinary steers are prepared after it.
                    if dure_app::agent_input_is_unconfirmed(effect.provider_receipt.as_ref())
                        || effect.state == AgentTurnEffectStateV1::Uncertain
                        || (effect.state == AgentTurnEffectStateV1::Prepared
                            && effect.timeline_cursor.sequence <= receipt.timeline_cursor.sequence)
                    {
                        tx.commit()
                            .await
                            .map_err(|error| map_sqlx("inspect_agent_input", error))?;
                        return Ok(AgentInputInspectionV1 {
                            input: Some(AgentInputReceiptV1::Turn { receipt: effect }),
                            wait: None,
                        });
                    }
                    if receipt.state == AgentQueuedTurnStateV1::Dispatched
                        && effect.state == AgentTurnEffectStateV1::Accepted
                    {
                        // A queued steer joins an existing turn. Only inspection
                        // follows its confirmed turn. Keep the stored admission
                        // intact for retries under the original idempotency key.
                        receipt.intent.turn_id = effect.intent.turn_id;
                    }
                }
                Some(AgentInputReceiptV1::Queued { receipt })
            } else {
                effect.map(|receipt| AgentInputReceiptV1::Turn { receipt })
            };
            let wait = match (runtime, &receipt) {
                (Some(runtime), Some(input)) => {
                    input_wait_on(&mut tx, &binding, input, runtime).await?
                }
                _ => None,
            };
            tx.commit()
                .await
                .map_err(|error| map_sqlx("inspect_agent_input", error))?;
            Ok(AgentInputInspectionV1 {
                input: receipt,
                wait,
            })
        })
    }

    fn queue_agent_input<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
        route: AgentQueuedInputRouteV1<'a>,
    ) -> DomainStoreFuture<'a, AgentQueuedTurnRecordV1> {
        Box::pin(async move {
            intent.validate()?;
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("enqueue_agent_turn", error))?;
            if let Some(receipt) = receipt_on(
                &mut tx,
                &intent.interaction_session_id,
                &intent.client_message_id,
            )
            .await?
            {
                if receipt.intent != *intent {
                    return Err(DomainStoreErrorV1::IdempotencyConflict {
                        reason: "queued input key has different input".into(),
                    });
                }
                return Ok(receipt);
            }
            let binding =
                validate_current_runtime(&mut tx, &intent.interaction_session_id, &intent.runtime)
                    .await?;
            crate::agent_runtime_close::ensure_open_on(&mut tx, &binding.agent_id).await?;
            ensure_runs_queued_input_on(&mut tx, &binding.agent_id).await?;
            let already_started: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM agent_turn_effects WHERE interaction_session_id = ?1 AND client_message_id = ?2)")
                .bind(intent.interaction_session_id.as_str()).bind(intent.client_message_id.as_str())
                .fetch_one(&mut *tx).await.map_err(|error| map_sqlx("enqueue_agent_turn", error))?;
            if already_started {
                return Err(conflict(
                    &intent.client_message_id,
                    "this input already has a turn effect",
                ));
            }
            // A provider event may have accepted the original between the
            // caller's receipt read and this write under its second ID. Only
            // an accepted original stops the second copy (including when the
            // original was accepted inside a batch); unconfirmed or unanswered
            // deliveries from Dure must still retry rather than vanish
            // silently (#5208). A backend returning a previously queued message
            // after an unread cut has a queue receipt of its own (#3633).
            if let Some(original) = original_effect_on(&mut tx, intent).await?
                && original.state == AgentTurnEffectStateV1::Accepted
            {
                let original_queued = receipt_on(
                    &mut tx,
                    &intent.interaction_session_id,
                    &original.intent.client_message_id,
                )
                .await?;
                let same_text = original.intent.input == intent.input
                    || original_queued
                        .as_ref()
                        .is_some_and(|queued| queued.intent.input == intent.input);
                if same_text
                    && (matches!(route, AgentQueuedInputRouteV1::Sent) || original_queued.is_none())
                {
                    return Err(conflict(
                        &intent.client_message_id,
                        "the provider already accepted the original input",
                    ));
                }
            }
            let place = if matches!(route, AgentQueuedInputRouteV1::First(_)) {
                place_before_all_on(&mut tx, &intent.interaction_session_id).await?
            } else {
                None
            };
            let receipt = record_on(
                &mut tx,
                &binding,
                intent,
                AgentQueuedTurnStateV1::Queued,
                intent.requested_at_ms,
                place,
            )
            .await?;
            crate::agent_person_inputs::record_on(&mut tx, intent, origin).await?;
            match route {
                // The person's own input has its mark already.
                AgentQueuedInputRouteV1::Sent => {
                    if origin.is_none() {
                        crate::agent_sent_inputs::record_on(&mut tx, intent).await?;
                    }
                }
                AgentQueuedInputRouteV1::Backend(Some(notice))
                | AgentQueuedInputRouteV1::First(notice) => {
                    crate::remote_message_notices::put_on(
                        &mut tx,
                        &intent.interaction_session_id,
                        &intent.client_message_id,
                        notice,
                    )
                    .await?;
                }
                AgentQueuedInputRouteV1::Backend(None) => {}
            }
            // The notice of a cut turn was put together before this write:
            // it waits without a message its sender deleted since (#5005).
            let at_ms = intent.requested_at_ms;
            let reworded =
                crate::agent_queued_steer::notice_waits_on(&mut tx, &binding, intent, at_ms);
            let receipt = if reworded.await? {
                let (session, id) = (&intent.interaction_session_id, &intent.client_message_id);
                // Withdrawn with its first message left, it has no record
                // any more (#5068): it does not wait.
                let withdrawn = AgentQueuedTurnStateV1::Canceled;
                let now = receipt_on(&mut tx, session, id).await?;
                now.unwrap_or(AgentQueuedTurnRecordV1 {
                    state: withdrawn,
                    ..receipt
                })
            } else {
                receipt
            };
            tx.commit()
                .await
                .map_err(|error| map_sqlx("enqueue_agent_turn", error))?;
            Ok(receipt)
        })
    }

    fn cancel_queued_agent_turn_unless<'a>(
        &'a self,
        request: &'a AgentCancelQueuedTurnV1,
        at_ms: i64,
        awaiting: &'a (dyn Fn(&AgentInteractionBindingV1) -> bool + Sync),
    ) -> DomainStoreFuture<'a, AgentQueuedTurnRecordV1> {
        Box::pin(async move {
            if request.schema_version != 1 || at_ms < 0 {
                return Err(DomainStoreErrorV1::InvalidRecord {
                    field: "request",
                    reason: "unsupported schema or invalid timestamp".into(),
                });
            }
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("cancel_queued_turn", error))?;
            let mut receipt = receipt_on(
                &mut tx,
                &request.interaction_session_id,
                &request.client_message_id,
            )
            .await?
            .ok_or_else(|| DomainStoreErrorV1::NotFound {
                entity: "agent_queued_turn",
                id: request.client_message_id.to_string(),
            })?;
            if request.client_message_id.as_str().ends_with("-first") && sqlx::query_scalar::<_,bool>(
                "SELECT EXISTS(SELECT 1 FROM agent_context_actions WHERE chat=?1 AND input_id=?2 AND active)")
                .bind(request.interaction_session_id.as_str()).bind(request.client_message_id.as_str()).fetch_one(&mut *tx).await
                .map_err(|e|map_sqlx("cancel_queued_turn",e))?{
                return Err(conflict(&request.client_message_id,"the handover starts this conversation"));
            }
            match receipt.state {
                AgentQueuedTurnStateV1::Canceled => return Ok(receipt),
                AgentQueuedTurnStateV1::Dispatched => {
                    return Err(conflict(
                        &request.client_message_id,
                        "the input has already been dispatched",
                    ));
                }
                AgentQueuedTurnStateV1::Queued => {}
            }
            let binding = required_binding(&mut tx, &request.interaction_session_id).await?;
            if let Some(effect) = turn_effect_on(
                &mut tx,
                &request.interaction_session_id,
                &request.client_message_id,
            )
            .await?
                && effect.state == AgentTurnEffectStateV1::Prepared
                && effect.intent.runtime == binding.runtime
                && awaiting(&binding)
            {
                return Err(conflict(
                    &request.client_message_id,
                    "the provider may already have taken this input",
                ));
            }
            // Withdrawn as it reads now, before what waits in it is heard.
            receipt.intent =
                crate::child_result_notices::as_it_reads_on(&mut tx, receipt.intent).await?;
            // Dure's other notices never change while they wait: the
            // revision a person saw is its own, and no child's.
            let seen = request.notice_revision.as_deref();
            let seen = match crate::remote_message_notices::notice_on(
                &mut tx,
                &request.interaction_session_id,
                &request.client_message_id,
            )
            .await?
            {
                Some(notice) if seen.is_some_and(|seen| seen != notice.revision) => {
                    return Err(DomainStoreErrorV1::IdentityConflict {
                        entity: "agent_notice",
                        id: request.client_message_id.to_string(),
                        reason: "the notice changed since that revision".into(),
                    });
                }
                Some(_) => None,
                None => seen,
            };
            crate::child_result_notices::withdraw_notice_on(
                &mut tx,
                &request.interaction_session_id,
                &request.client_message_id,
                seen,
            )
            .await?;
            let result = record_state_on(
                &mut tx,
                &binding,
                &receipt.intent,
                AgentQueuedTurnStateV1::Canceled,
                at_ms,
            )
            .await?;
            tx.commit()
                .await
                .map_err(|error| map_sqlx("cancel_queued_turn", error))?;
            Ok(result)
        })
    }

    fn read_queued_agent_turns<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        after_sequence: i64,
    ) -> DomainStoreFuture<'a, AgentQueuedInputPageV1> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .begin()
                .await
                .map_err(|error| map_sqlx("read_queued_turns", error))?;
            required_binding(&mut connection, session).await?;
            let page = pending_on(&mut connection, session, after_sequence).await?;
            connection
                .commit()
                .await
                .map_err(|error| map_sqlx("read_queued_turns", error))?;
            Ok(page)
        })
    }

    fn agents_with_queued_turns(&self) -> DomainStoreFuture<'_, Vec<AgentIdV1>> {
        Box::pin(async move {
            let eligible = not_unconfirmed_fallback_sql(1);
            sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(format!(
                "SELECT DISTINCT session.agent_id \
                 FROM agent_queued_turns AS queued \
                 JOIN agent_interaction_sessions AS session USING (interaction_session_id) \
                 WHERE queued.state = 'queued' AND {eligible} \
                   AND NOT EXISTS ( \
                       SELECT 1 FROM agent_runtime_selections AS selections \
                       WHERE selections.agent_id = session.agent_id \
                         AND selections.interaction_profile != 'structured_protocol' \
                   ) \
                   AND NOT EXISTS ( \
                       SELECT 1 FROM agent_runtime_selections AS selections \
                       JOIN agent_runtime_closes AS closes ON {EFFECTIVE_CLOSE} \
                       WHERE selections.agent_id = session.agent_id AND closes.state = 'stopped' \
                   ) \
                 ORDER BY session.agent_id"
            )))
            .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
            .fetch_all(&self.pool)
            .await
            .map_err(|error| map_sqlx("read_queued_agents", error))?
            .into_iter()
            .map(|id| AgentIdV1::new(id).map_err(|error| corrupt_identifier("queued agent", error)))
            .collect()
        })
    }

    fn take_resting_handover<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        at_ms: i64,
    ) -> DomainStoreFuture<'a, bool> {
        Box::pin(async move {
            let failed = |error| map_sqlx("take_resting_handover", error);
            let mut connection = self.pool.acquire().await.map_err(failed)?;
            let binding = validate_current_runtime(&mut connection, session, runtime).await?;
            if next_resting_handover_on(&mut connection, &binding)
                .await?
                .is_none()
            {
                return Ok(false);
            }
            drop(connection);
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(failed)?;
            let binding = validate_current_runtime(&mut tx, session, runtime).await?;
            if awaits_handover_on(&mut tx, &binding).await? {
                return Ok(false);
            }
            let Some((handover, notice)) = next_resting_handover_on(&mut tx, &binding).await?
            else {
                return Ok(false);
            };
            let taken = AgentQueuedTurnStateV1::Dispatched;
            record_state_on(&mut tx, &binding, &handover, taken, at_ms).await?;
            crate::agent_timeline::append_notice_on(&mut tx, &binding, &handover, notice, at_ms)
                .await?;
            tx.commit().await.map_err(failed)?;
            Ok(true)
        })
    }

    fn queued_input_waits<'a>(
        &'a self,
        sessions: &'a [AgentInteractionSessionIdV1],
    ) -> DomainStoreFuture<'a, BTreeMap<AgentInteractionSessionIdV1, AgentQueuedInputWaitV1>> {
        Box::pin(async move {
            // One conversation named twice counts once.
            let asked: BTreeSet<&str> = sessions.iter().map(|session| session.as_str()).collect();
            let asked = serde_json::to_string(&asked)
                .map_err(|error| serialization("listed conversations", error))?;
            sqlx::query_as::<_, (String, i64, i64)>(sqlx::AssertSqlSafe(input_waits_sql()))
                .bind(asked)
                .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                .fetch_all(&self.pool)
                .await
                .map_err(|error| map_sqlx("read_queued_input_waits", error))?
                .into_iter()
                .map(|(session, count, since_ms)| {
                    AgentInteractionSessionIdV1::new(session)
                        .map(|session| (session, AgentQueuedInputWaitV1 { count, since_ms }))
                        .map_err(|error| corrupt_identifier("queued conversation", error))
                })
                .collect()
        })
    }

    fn has_queued_agent_turns<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
    ) -> DomainStoreFuture<'a, bool> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_queued_turns", error))?;
            has_pending_on(&mut connection, session).await
        })
    }

    fn prepare_queued_agent_turn_with_admission<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        dispatched_at_ms: i64,
        defer: bool,
        quiet: Option<&'a dure_app::AgentTimelineActiveTurnV1>,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>> {
        Box::pin(async move {
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("prepare_queued_turn", error))?;
            let binding = validate_current_runtime(&mut tx, session, runtime).await?;
            if context::held(&mut tx, session, false).await?
                || awaits_handover_on(&mut tx, &binding).await?
            {
                return Ok(None);
            }
            let QueueStart::Open { unanswered, next } =
                queue_start_on(&mut tx, &binding, quiet).await?
            else {
                return Ok(None);
            };
            for intent in unanswered {
                crate::agent_timeline::settle_unanswered_on(
                    &mut tx,
                    &binding,
                    &intent,
                    dispatched_at_ms,
                )
                .await?;
            }
            let Some(mut queued) = next else {
                // Settling the last unanswered input is itself a queue change.
                tx.commit()
                    .await
                    .map_err(|error| map_sqlx("prepare_queued_turn", error))?;
                return Ok(None);
            };
            // On a non-deferred start, the person's messages go first unless
            // the head is Dure's LostAnswer question (#4436), the handover to
            // another provider, which knows nothing of the work before it
            // (#2857), an active context-action fence, or an unread cut-turn
            // message (#5208).
            if !defer {
                let head_stays_first = crate::remote_message_notices::notice_on(
                    &mut tx,
                    session,
                    &queued.client_message_id,
                )
                .await?
                .is_some_and(|notice| {
                    notice.kind == AgentNoticeKindV1::LostAnswer || notice.provider.is_some()
                });
                let head_is_context_fence =
                    crate::agent_queued_steer::active_context_input_id_on(&mut tx, session)
                        .await?
                        .is_some();
                let head_is_cut_copy =
                    crate::agent_queued_steer::given_again_on(&mut tx, &queued).await?;
                let mut selected_person = crate::agent_queued_steer::is_person_input_on(
                    &mut tx,
                    session,
                    &queued.client_message_id,
                )
                .await?;
                if !selected_person
                    && !head_stays_first
                    && !head_is_context_fence
                    && !head_is_cut_copy
                {
                    let person_sql = format!(
                        "SELECT queued.record_json {} \
                         AND EXISTS (SELECT 1 FROM agent_person_inputs AS person \
                             WHERE person.interaction_session_id = queued.interaction_session_id \
                               AND person.client_message_id = queued.client_message_id) \
                         AND NOT EXISTS (SELECT 1 FROM agent_turn_effects AS effect \
                             WHERE effect.interaction_session_id = queued.interaction_session_id \
                               AND effect.client_message_id = queued.client_message_id) \
                         ORDER BY queued.queued_sequence LIMIT 1",
                        turn_inputs_sql()
                    );
                    if let Some(source) =
                        sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(person_sql))
                            .bind(session.as_str())
                            .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                            .fetch_optional(&mut *tx)
                            .await
                            .map_err(|error| map_sqlx("claim_queued_turn", error))?
                    {
                        queued = decode(&source)?.intent;
                        selected_person = true;
                    }
                }
                let batch = if selected_person {
                    Vec::new()
                } else {
                    let batch_sql = format!(
                        "SELECT queued.record_json {} \
                         AND queued.queued_sequence >= ( \
                             SELECT queued_sequence FROM agent_queued_turns \
                             WHERE interaction_session_id = ?1 AND client_message_id = ?3) \
                         ORDER BY queued.queued_sequence LIMIT ?4",
                        turn_inputs_sql()
                    );
                    let raw = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(batch_sql))
                        .bind(session.as_str())
                        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                        .bind(queued.client_message_id.as_str())
                        .bind(crate::agent_queued_steer::MAX_QUEUED_BATCH_SCAN)
                        .fetch_all(&mut *tx)
                        .await
                        .map_err(|error| map_sqlx("claim_queued_turn", error))?;
                    let records = raw
                        .into_iter()
                        .map(|source| decode(&source))
                        .collect::<Result<Vec<_>, _>>()?;
                    crate::agent_queued_steer::select_batch_on(
                        &mut tx,
                        session,
                        &binding.timeline_epoch,
                        records,
                        false,
                    )
                    .await?
                };
                if batch.len() >= 2 {
                    let combined_input = crate::agent_queued_steer::render_batch_input(&batch);
                    let mut sender_flags = Vec::with_capacity(batch.len());
                    for member in &batch {
                        let (person, mut client) =
                            crate::agent_queued_steer::sender_on(&mut tx, &member.queued.intent)
                                .await?;
                        if member.notice.is_none() {
                            client |= crate::agent_queued_steer::given_again_on(
                                &mut tx,
                                &member.queued.intent,
                            )
                            .await?;
                        }
                        sender_flags.push((person, client));
                    }
                    for member in &batch {
                        record_state_on(
                            &mut tx,
                            &binding,
                            &member.queued.intent,
                            AgentQueuedTurnStateV1::Dispatched,
                            dispatched_at_ms,
                        )
                        .await?;
                    }
                    let primary_member = &batch[0];
                    let primary_intent = AgentStartTurnIntentV1 {
                        runtime: binding.runtime.clone(),
                        requested_at_ms: dispatched_at_ms,
                        input: combined_input.clone(),
                        ..primary_member.queued.intent.clone()
                    };
                    let prepared = crate::agent_timeline::prepare_start_on(
                        &mut tx,
                        &primary_intent,
                        Some(input_body(None, combined_input)),
                        quiet,
                        false,
                    )
                    .await?;
                    let secondary: Vec<(
                        AgentStartTurnIntentV1,
                        Option<dure_app::AgentNoticeV1>,
                        bool,
                        i64,
                    )> = batch[1..]
                        .iter()
                        .zip(&sender_flags[1..])
                        .map(|(member, &(person, client))| {
                            (
                                AgentStartTurnIntentV1 {
                                    runtime: binding.runtime.clone(),
                                    turn_id: primary_intent.turn_id.clone(),
                                    requested_at_ms: dispatched_at_ms,
                                    ..member.queued.intent.clone()
                                },
                                member.notice.clone(),
                                person || client,
                                member.queued.intent.requested_at_ms,
                            )
                        })
                        .collect();
                    let primary_protected = sender_flags[0].0 || sender_flags[0].1;
                    crate::agent_timeline::record_batch_members_on(
                        &mut tx,
                        &prepared,
                        &primary_member.queued.intent.input,
                        primary_member.notice.as_ref(),
                        primary_protected,
                        primary_member.queued.intent.requested_at_ms,
                        &secondary,
                    )
                    .await?;
                    tx.commit()
                        .await
                        .map_err(|error| map_sqlx("prepare_queued_turn", error))?;
                    return Ok(Some(prepared));
                }
            }
            // Dure's notice says what waits in it now, which is heard in this
            // same transaction, and is recorded taken as it said it.
            let taken = crate::child_result_notices::take_notice_on(
                &mut tx,
                session,
                &queued.client_message_id,
            )
            .await?;
            if let Some((_, text)) = &taken {
                queued.input.clone_from(text);
            }
            // Dure's other notices wait beside their input, read before it
            // leaves the queue: a link's input is its notice of who it is
            // from, and the agent's input the framed message. One a newer
            // Dure left is recorded as the input it is, never written back.
            let taken = match taken {
                Some((notice, _)) => Some(notice),
                None => crate::remote_message_notices::notice_on(
                    &mut tx,
                    session,
                    &queued.client_message_id,
                )
                .await?
                .filter(|notice| notice.kind != AgentNoticeKindV1::Unknown),
            };
            // Dispatch consumes the client mark. Keep ownership in the prepared
            // effect so an interrupted queued start can be settled after restart.
            let (person, mut client) =
                crate::agent_queued_steer::sender_on(&mut tx, &queued).await?;
            if taken.is_none() {
                client |= crate::agent_queued_steer::given_again_on(&mut tx, &queued).await?;
            }
            let background_start = !defer
                && !person
                && !client
                && !crate::agent_queued_steer::is_context_action_input(
                    queued.client_message_id.as_str(),
                    crate::agent_queued_steer::active_context_input_id_on(&mut tx, session)
                        .await?
                        .as_deref(),
                );
            let delivered_input = if !person
                && !client
                && crate::agent_queued_steer::original_unanswered_on(
                    &mut tx,
                    &binding.timeline_epoch,
                    &queued,
                )
                .await?
            {
                with_possible_duplicate_note_for_body(taken.as_ref(), &queued.input)
            } else {
                queued.input.clone()
            };
            let body = if defer {
                // Reserve a distinct local turn for this attempt, keeping
                // the original queue receipt and client message ID. A
                // pre-admission backend prepares the queue's *original*
                // turn. Its idempotency check then rolls back dispatch
                // instead of silently spending this unanswered input.
                let attempt = crate::agent_timeline::stable_item_id(
                    "cloud-attempt",
                    &(
                        session,
                        &queued.turn_id,
                        &queued.client_message_id,
                        dispatched_at_ms,
                    ),
                )?;
                queued.turn_id = dure_app::AgentTurnIdV1::new(attempt.as_str())
                    .map_err(|error| corrupt_identifier("queued cloud turn", error))?;
                if let Some(notice) = taken {
                    crate::remote_message_notices::put_on(
                        &mut tx,
                        session,
                        &queued.client_message_id,
                        &notice,
                    )
                    .await?;
                }
                None
            } else {
                record_state_on(
                    &mut tx,
                    &binding,
                    &queued,
                    AgentQueuedTurnStateV1::Dispatched,
                    dispatched_at_ms,
                )
                .await?;
                Some(input_body(taken, delivered_input.clone()))
            };
            let intent = AgentStartTurnIntentV1 {
                runtime: binding.runtime,
                requested_at_ms: dispatched_at_ms,
                input: delivered_input,
                ..queued
            };
            let prepared = crate::agent_timeline::prepare_start_on(
                &mut tx,
                &intent,
                body,
                quiet,
                background_start,
            )
            .await?;
            tx.commit()
                .await
                .map_err(|error| map_sqlx("prepare_queued_turn", error))?;
            Ok(Some(prepared))
        })
    }
}
