//! Queued input joins a running turn that can now take it.
//! The existing queue claim and steer journal are one write.
//!
//! Input the agent never heard waits again under its second ID, written in
//! the transaction that records what became of it under its own: a steer its
//! provider refused ([`requeue_refused_on`]), and the messages of a turn its
//! provider's process ended without reading ([`requeue_unread_on`]). Input
//! whose sender deleted its message while a turn held it is withdrawn there
//! ahead of that ([`crate::SqliteDomainStore::withdraw_held_agent_input`]),
//! and the notice of a cut turn that waits goes on without that message
//! ([`leave_out_of_notices_on`]).

use dure_app::{
    AgentClientMessageIdV1, AgentInputOriginV1, AgentInteractionBindingV1,
    AgentInteractionSessionIdV1, AgentNoticeKindV1, AgentNoticeV1, AgentProviderRuntimeFenceV1,
    AgentQueuedSteerV1, AgentQueuedTurnRecordV1, AgentQueuedTurnStateV1, AgentStartTurnIntentV1,
    AgentTimelineEpochV1, AgentTimelineItemBodyV1, AgentTimelineItemIdV1,
    AgentTimelineLifecycleStateV1, AgentTimelineRowV1, AgentTurnEffectReceiptV1,
    AgentTurnFailureReasonV1, AgentTurnIdV1, DomainStoreErrorV1,
};
use sqlx::{SqliteConnection, SqlitePool};

use crate::agent_queue::{queue_at_on, receipt_on, record_state_on};
use crate::agent_runtime_transition::active_transition_on;
use crate::agent_timeline::{
    CutTurn, active_turn_for_session, binding_on, record_steer_intent_on, timeline_cursor_on,
    timeline_row_from_row, turn_effect_on, validate_current_runtime,
};
use crate::error::{corrupt_identifier, map_sqlx, serialization};

pub(crate) const SAME_TURN_REFUSAL_PAUSES_MS: &[i64] = &[
    60_000, 120_000, 240_000, 480_000, 960_000, 1_920_000, 3_600_000,
];
const MAX_REQUEUEABLE_ID_LEN: usize = 153;

fn clean_refusal_sql(alias: &str) -> String {
    format!(
        "{alias}.state = 'failed' AND {alias}.runtime_generation = ?2 \
         AND {alias}.provider_epoch = ?3 AND {alias}.turn_id = ?6 \
         AND {alias}.provider_receipt_json IS NOT NULL \
         AND COALESCE(json_extract({alias}.provider_receipt_json, '$.errorCode'), '') NOT IN (?4, ?5)"
    )
}

const ORIGINAL_SQL: &str = "failed.interaction_session_id = queued.interaction_session_id \
     AND failed.client_message_id = substr(queued.client_message_id, 1, length(queued.client_message_id) - 7) \
     AND substr(queued.client_message_id, -7) = '-queued'";

/// The immediate parent is a clean refusal. Stop at the first missing or
/// different ancestor, with at most one primary-key lookup per further step.
/// Selection and the continuation timer use exactly the same deadline.
static RETRY_AT_SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    use std::fmt::Write;
    let mut sql = String::from("failed.updated_at_ms + CASE ");
    let (&cap, steps) = SAME_TURN_REFUSAL_PAUSES_MS.split_last().unwrap();
    let refusal = clean_refusal_sql("ancestor");
    for (i, pause) in steps.iter().enumerate() {
        let length = 7 * (i + 2);
        write!(sql,
            "WHEN substr(queued.client_message_id, -{length}, 7) != '-queued' \
             OR NOT EXISTS (SELECT 1 FROM agent_turn_effects AS ancestor \
               WHERE ancestor.interaction_session_id = queued.interaction_session_id \
                 AND ancestor.client_message_id = substr(queued.client_message_id, 1, length(queued.client_message_id) - {length}) \
                 AND {refusal}) THEN {pause} "
        ).unwrap();
    }
    write!(sql, "ELSE {cap} END").unwrap();
    sql
});

const PERSON_SQL: &str = "EXISTS (SELECT 1 FROM agent_person_inputs AS person \
    WHERE person.interaction_session_id = queued.interaction_session_id \
      AND person.client_message_id = queued.client_message_id)";
const SENT_SQL: &str = "EXISTS (SELECT 1 FROM agent_sent_inputs AS sent \
    WHERE sent.interaction_session_id = queued.interaction_session_id \
      AND sent.client_message_id = queued.client_message_id)";

pub(crate) fn next_retry_sql() -> String {
    format!(
        "SELECT MIN({}) FROM agent_queued_turns AS queued CROSS JOIN agent_turn_effects AS failed \
         WHERE queued.interaction_session_id = ?1 AND queued.state = 'queued' \
           AND length(queued.client_message_id) <= {MAX_REQUEUEABLE_ID_LEN} \
           AND {ORIGINAL_SQL} AND {} AND (NOT ?7 OR {PERSON_SQL} OR {SENT_SQL})",
        *RETRY_AT_SQL,
        clean_refusal_sql("failed")
    )
}

/// Which waiting input is looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Waiting {
    /// The person's own.
    Person,
    /// Everything other than the person's own (disjoint from [`Self::Person`]).
    NonPerson,
    /// What a client sent to the agent, such as a `dure send`
    /// ([`crate::agent_sent_inputs`]).
    Sent,
}

impl Waiting {
    pub(crate) fn next(self) -> String {
        format!(
            "SELECT queued.record_json {} ORDER BY queued.queued_sequence LIMIT 1",
            self.eligible()
        )
    }

    pub(crate) fn next_batch(self) -> String {
        format!(
            "SELECT queued.record_json {} ORDER BY queued.queued_sequence LIMIT ?8",
            self.eligible()
        )
    }

    fn eligible(self) -> String {
        let origin = match self {
            Self::Person => PERSON_SQL.into(),
            Self::NonPerson => format!("NOT {PERSON_SQL}"),
            Self::Sent => SENT_SQL.into(),
        };
        let protected = if self == Self::NonPerson {
            SENT_SQL
        } else {
            "1"
        };
        // A lost reply waits for another process, and for personal or sent
        // input it stays excluded forever. Only definite refusals use a timer.
        format!(
            "FROM agent_queued_turns AS queued \
             WHERE queued.interaction_session_id = ?1 AND queued.state = 'queued' \
               AND length(queued.client_message_id) <= {MAX_REQUEUEABLE_ID_LEN} \
               AND {origin} AND NOT EXISTS (SELECT 1 FROM agent_turn_effects AS failed \
                 WHERE {ORIGINAL_SQL} AND ( \
                    json_extract(failed.provider_receipt_json, '$.errorCode') = ?4 \
                    OR (json_extract(failed.provider_receipt_json, '$.errorCode') = ?5 AND {protected}) \
                    OR (failed.state = 'failed' AND failed.runtime_generation = ?2 \
                        AND failed.provider_epoch = ?3 AND (failed.provider_receipt_json IS NULL \
                        OR json_extract(failed.provider_receipt_json, '$.errorCode') = ?5)) \
                    OR ({} AND (?7 IS NULL OR {} > ?7))))",
            clean_refusal_sql("failed"),
            *RETRY_AT_SQL
        )
    }

    pub(crate) fn position(self) -> String {
        format!(
            "SELECT COUNT(*), MAX(queued.client_message_id = ?8), \
             COUNT(*) FILTER (WHERE queued.queued_sequence < (SELECT queued_sequence \
                FROM agent_queued_turns WHERE interaction_session_id = ?1 AND client_message_id = ?8)) {}",
            self.eligible()
        )
    }
}

pub(crate) async fn next_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
    turn_id: &AgentTurnIdV1,
    at_ms: Option<i64>,
    waiting: Waiting,
) -> Result<Option<String>, DomainStoreErrorV1> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(waiting.next()))
        .bind(session.as_str())
        .bind(&runtime.runtime_generation)
        .bind(&runtime.provider_epoch)
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .bind(dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE)
        .bind(turn_id.as_str())
        .bind(at_ms)
        .fetch_optional(connection)
        .await
        .map_err(|error| map_sqlx("prepare_queued_steer", error))
}

async fn next_batch_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
    turn_id: &AgentTurnIdV1,
    at_ms: Option<i64>,
    waiting: Waiting,
    limit: i64,
) -> Result<Vec<String>, DomainStoreErrorV1> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(waiting.next_batch()))
        .bind(session.as_str())
        .bind(&runtime.runtime_generation)
        .bind(&runtime.provider_epoch)
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .bind(dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE)
        .bind(turn_id.as_str())
        .bind(at_ms)
        .bind(limit)
        .fetch_all(connection)
        .await
        .map_err(|error| map_sqlx("prepare_queued_steer", error))
}

/// The input that next joins a running turn that carries the person's
/// message: the person's own, then what was sent to the agent. The backend's
/// own deliveries wait for the next turn (#3568).
pub(crate) async fn next_for_person_turn_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
    turn_id: &AgentTurnIdV1,
    at_ms: Option<i64>,
) -> Result<Option<String>, DomainStoreErrorV1> {
    Ok(
        first_on(connection, session, runtime, turn_id, at_ms, PERSON_TURN)
            .await?
            .map(|(_, input)| input),
    )
}

const PERSON_TURN: &[Waiting] = &[Waiting::Person, Waiting::Sent];
const ANY_TURN: &[Waiting] = &[Waiting::Person, Waiting::NonPerson];

/// Ordinary non-refused messages batch once at least this many have piled up.
/// Refused-steer piles batch starting at two messages so an old backlog drains
/// in one or a few turns without altering two- or three-message FIFO flows.
const MIN_ORDINARY_BATCH_MESSAGES: usize = 4;

async fn first_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
    turn_id: &AgentTurnIdV1,
    at_ms: Option<i64>,
    order: &[Waiting],
) -> Result<Option<(Waiting, String)>, DomainStoreErrorV1> {
    for &waiting in order {
        if let Some(input) = next_on(connection, session, runtime, turn_id, at_ms, waiting).await? {
            return Ok(Some((waiting, input)));
        }
    }
    Ok(None)
}

/// Maximum number of queued rows inspected when assembling one combined batch.
pub(crate) const MAX_QUEUED_BATCH_SCAN: i64 = 256;

/// One eligible queued non-person message selected for a combined batch (#5208).
pub(crate) struct BatchMember {
    pub(crate) queued: AgentQueuedTurnRecordV1,
    pub(crate) notice: Option<AgentNoticeV1>,
    pub(crate) sender_label: Option<String>,
    pub(crate) possible_duplicate: bool,
}

pub(crate) fn batch_sender_label(text: &str, notice: Option<&AgentNoticeV1>) -> Option<String> {
    if let Some(AgentNoticeV1 {
        kind: AgentNoticeKindV1::RemoteMessage,
        sender: Some(sender),
        ..
    }) = notice
    {
        return Some(sender.label.clone());
    }
    dure_app::queued_message_sender_from_input(text).map(str::to_owned)
}

pub(crate) async fn is_person_input_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    id: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_person_inputs \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2)",
    )
    .bind(session.as_str())
    .bind(id.as_str())
    .fetch_one(connection)
    .await
    .map_err(|error| map_sqlx("read_queued_input_origin", error))
}

pub(crate) async fn is_protected_input_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    id: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_person_inputs \
            WHERE interaction_session_id = ?1 AND client_message_id = ?2) \
         OR EXISTS(SELECT 1 FROM agent_sent_inputs \
            WHERE interaction_session_id = ?1 AND client_message_id = ?2)",
    )
    .bind(session.as_str())
    .bind(id.as_str())
    .fetch_one(connection)
    .await
    .map_err(|error| map_sqlx("read_queued_input_protected", error))
}

pub(crate) async fn active_context_input_id_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
) -> Result<Option<String>, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT input_id FROM agent_context_actions WHERE chat = ?1 AND active != 0 LIMIT 1",
    )
    .bind(session.as_str())
    .fetch_optional(connection)
    .await
    .map_err(|error| map_sqlx("read_active_context_action_input", error))
}

pub(crate) fn is_context_action_input(id: &str, context_input_id: Option<&str>) -> bool {
    let Some(cid) = context_input_id else {
        return false;
    };
    id == cid
        || id
            .strip_prefix(cid)
            .is_some_and(|rest| rest.starts_with("-queued"))
}

async fn is_refused_fallback_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
) -> Result<bool, DomainStoreErrorV1> {
    let Some(original) = dure_app::refused_steer_original_id(intent.client_message_id.as_str())
    else {
        return Ok(false);
    };
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_turn_effects \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2 \
           AND state = 'failed' AND provider_receipt_json IS NOT NULL \
           AND COALESCE(json_extract(provider_receipt_json, '$.recovered'), 0) = 0)",
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(original)
    .fetch_one(connection)
    .await
    .map_err(|error| map_sqlx("read_input_refused_fallback", error))
}

async fn is_refused_start_effect_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    timeline_epoch: &AgentTimelineEpochV1,
    client_message_id: &str,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT EXISTS( \
             SELECT 1 \
             FROM agent_turn_effects AS e \
             JOIN agent_timeline_rows AS started INDEXED BY agent_timeline_rows_lifecycle \
               ON started.interaction_session_id = e.interaction_session_id \
              AND started.timeline_epoch = ?3 \
              AND started.body_type = 'lifecycle' \
              AND started.lifecycle_state = 'turn_started' \
              AND started.turn_id = e.turn_id \
             JOIN agent_turn_effects AS starter \
               ON starter.interaction_session_id = e.interaction_session_id \
              AND starter.client_message_id = started.client_message_id \
             WHERE e.interaction_session_id = ?1 \
               AND e.client_message_id = ?2 \
               AND (e.client_message_id = started.client_message_id \
                    OR e.timeline_sequence = started.sequence + 1) \
               AND e.state = 'failed' \
               AND starter.state = 'failed' \
               AND COALESCE(json_extract(e.provider_receipt_json, '$.errorCode'), '') NOT IN (?4, ?5) \
               AND COALESCE(json_extract(starter.provider_receipt_json, '$.errorCode'), '') NOT IN (?4, ?5))",
    )
    .bind(session.as_str())
    .bind(client_message_id)
    .bind(timeline_epoch.as_str())
    .bind(dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE)
    .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    .fetch_one(connection)
    .await
    .map_err(|error| map_sqlx("read_input_refused_start", error))
}

/// Whether `intent` has any `-queued` ancestor whose turn start was cleanly
/// refused by the provider (as distinct from a refused steer into an already
/// running turn or an unanswered attempt). Used so a refused batch start puts
/// its messages back individually once without looping forever when a provider
/// refuses every start (#5208).
pub(crate) async fn original_refused_start_on(
    connection: &mut SqliteConnection,
    timeline_epoch: &AgentTimelineEpochV1,
    intent: &AgentStartTurnIntentV1,
) -> Result<bool, DomainStoreErrorV1> {
    let mut current = intent.client_message_id.as_str();
    while let Some(original) = dure_app::refused_steer_original_id(current) {
        if is_refused_start_effect_on(
            connection,
            &intent.interaction_session_id,
            timeline_epoch,
            original,
        )
        .await?
        {
            return Ok(true);
        }
        current = original;
    }
    Ok(false)
}

/// Whether `intent` has any `-queued` ancestor whose steer or batch start ended
/// without provider confirmation (interrupted by a backend stop with `NULL`
/// receipt, or timed out with `steer_unanswered` /
/// `agent_conversation_turn_unconfirmed`). Walking all `-queued` ancestors
/// keeps the possible-duplicate note across later clean refusals and prevents
/// a third unanswered delivery (#5208).
pub(crate) async fn original_unanswered_on(
    connection: &mut SqliteConnection,
    timeline_epoch: &AgentTimelineEpochV1,
    intent: &AgentStartTurnIntentV1,
) -> Result<bool, DomainStoreErrorV1> {
    let mut current = intent.client_message_id.as_str();
    while let Some(original) = dure_app::refused_steer_original_id(current) {
        let explicit_unanswered: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM agent_turn_effects \
             WHERE interaction_session_id = ?1 AND client_message_id = ?2 \
               AND state = 'failed' \
               AND json_extract(provider_receipt_json, '$.errorCode') IN (?3, ?4))",
        )
        .bind(intent.interaction_session_id.as_str())
        .bind(original)
        .bind(dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE)
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_input_unanswered_fallback", error))?;
        if explicit_unanswered {
            return Ok(true);
        }
        let legacy_null_failed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM agent_turn_effects \
             WHERE interaction_session_id = ?1 AND client_message_id = ?2 \
               AND state = 'failed' AND provider_receipt_json IS NULL)",
        )
        .bind(intent.interaction_session_id.as_str())
        .bind(original)
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_input_unanswered_fallback", error))?;
        if legacy_null_failed
            && !is_refused_start_effect_on(
                connection,
                &intent.interaction_session_id,
                timeline_epoch,
                original,
            )
            .await?
        {
            return Ok(true);
        }
        current = original;
    }
    Ok(false)
}

/// Collects a prefix of `records` that can be safely combined into a single
/// bounded input (#5208). Returns an empty vector whenever the queue should
/// take the single-message path instead.
pub(crate) async fn select_batch_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    timeline_epoch: &AgentTimelineEpochV1,
    records: Vec<AgentQueuedTurnRecordV1>,
    for_steer: bool,
) -> Result<Vec<BatchMember>, DomainStoreErrorV1> {
    if records.len() < 2 {
        return Ok(Vec::new());
    }
    let context_input_id = active_context_input_id_on(connection, session).await?;
    let child_notices =
        crate::child_result_notices::waiting_notices_on(connection, session).await?;
    let remote_notices = crate::remote_message_notices::waiting_on(connection, session).await?;
    let mut collected = Vec::with_capacity(records.len());
    let mut refused_count = 0usize;
    for queued in records {
        let id = &queued.intent.client_message_id;
        if is_person_input_on(connection, session, id).await? {
            break;
        }
        if is_context_action_input(id.as_str(), context_input_id.as_deref()) {
            break;
        }
        if requeued(&queued.intent).is_err() {
            break;
        }
        if turn_effect_on(connection, session, id).await?.is_some() {
            break;
        }
        if given_again_on(connection, &queued.intent).await? {
            break;
        }
        if child_notices.contains_key(id)
            || crate::child_result_refused::read_on(connection, session, id)
                .await?
                .and_then(|read| read.notice)
                .is_some()
        {
            break;
        }
        let notice = match remote_notices.get(id) {
            None => None,
            Some(notice) if notice.kind == AgentNoticeKindV1::RemoteMessage => Some(notice.clone()),
            Some(_) => break,
        };
        if dure_app::without_cut_notice(&queued.intent.input) != queued.intent.input.as_str() {
            break;
        }
        // Messages returned from a refused batch start run individually next,
        // matching main so a second refusal ends one message instead of
        // re-batching the pile in a loop (#5208).
        if !for_steer
            && original_refused_start_on(connection, timeline_epoch, &queued.intent).await?
        {
            break;
        }
        if is_refused_fallback_on(connection, &queued.intent).await? {
            refused_count += 1;
        }
        let protected = is_protected_input_on(connection, session, id).await?;
        let possible_duplicate = !protected
            && original_unanswered_on(connection, timeline_epoch, &queued.intent).await?;
        let sender_label = batch_sender_label(&queued.intent.input, notice.as_ref());
        collected.push(BatchMember {
            queued,
            notice,
            sender_label,
            possible_duplicate,
        });
    }
    if refused_count < 2 && collected.len() < MIN_ORDINARY_BATCH_MESSAGES {
        return Ok(Vec::new());
    }
    let entries: Vec<dure_app::QueuedBatchMessage<'_>> = collected
        .iter()
        .map(|member| dure_app::QueuedBatchMessage {
            sender: member.sender_label.as_deref(),
            requested_at_ms: member.queued.intent.requested_at_ms,
            text: member.queued.intent.input.as_str(),
            possible_duplicate: member.possible_duplicate,
        })
        .collect();
    let fit = dure_app::queued_batch_prefix_count(&entries, dure_app::MAX_QUEUED_BATCH_BYTES_V1);
    if fit < 2 {
        return Ok(Vec::new());
    }
    collected.truncate(fit);
    Ok(collected)
}

pub(crate) fn render_batch_input(batch: &[BatchMember]) -> String {
    let entries: Vec<dure_app::QueuedBatchMessage<'_>> = batch
        .iter()
        .map(|member| dure_app::QueuedBatchMessage {
            sender: member.sender_label.as_deref(),
            requested_at_ms: member.queued.intent.requested_at_ms,
            text: member.queued.intent.input.as_str(),
            possible_duplicate: member.possible_duplicate,
        })
        .collect();
    dure_app::queued_batch_with_messages(&entries)
}

pub(crate) async fn prepare(
    pool: &SqlitePool,
    session: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
    at_ms: i64,
) -> Result<Option<AgentQueuedSteerV1>, DomainStoreErrorV1> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| map_sqlx("prepare_queued_steer", error))?;
    let binding = validate_current_runtime(&mut tx, session, runtime).await?;
    let Some(candidate) = candidate_on(&mut tx, &binding, Some(at_ms)).await? else {
        return Ok(None);
    };
    let batch = if candidate.bucket != Waiting::Person {
        let raw = next_batch_on(
            &mut tx,
            session,
            runtime,
            &candidate.turn_id,
            Some(at_ms),
            candidate.bucket,
            MAX_QUEUED_BATCH_SCAN,
        )
        .await?;
        let records = raw
            .into_iter()
            .map(|source| {
                serde_json::from_str::<AgentQueuedTurnRecordV1>(&source)
                    .map_err(|error| serialization("queued steer", error))
            })
            .collect::<Result<Vec<_>, _>>()?;
        select_batch_on(&mut tx, session, &binding.timeline_epoch, records, true).await?
    } else {
        Vec::new()
    };
    if batch.len() >= 2 {
        let combined_input = render_batch_input(&batch);
        let mut sender_flags = Vec::with_capacity(batch.len());
        for member in &batch {
            let (person, mut client) = sender_on(&mut tx, &member.queued.intent).await?;
            if member.notice.is_none() {
                client |= given_again_on(&mut tx, &member.queued.intent).await?;
            }
            sender_flags.push((person, client));
        }
        let mut any_sent = false;
        for (member, &(person, client)) in batch.iter().zip(&sender_flags) {
            record_state_on(
                &mut tx,
                &binding,
                &member.queued.intent,
                AgentQueuedTurnStateV1::Dispatched,
                at_ms,
            )
            .await?;
            if client {
                crate::agent_sent_inputs::record_on(&mut tx, &member.queued.intent).await?;
            }
            any_sent |= person || client;
        }
        let primary_member = &batch[0];
        let primary_intent = AgentStartTurnIntentV1 {
            runtime: runtime.clone(),
            turn_id: candidate.turn_id.clone(),
            requested_at_ms: at_ms,
            input: combined_input,
            ..primary_member.queued.intent.clone()
        };
        let effect = record_steer_intent_on(&mut tx, &primary_intent, None).await?;
        let secondary: Vec<(AgentStartTurnIntentV1, Option<AgentNoticeV1>, bool, i64)> = batch[1..]
            .iter()
            .zip(&sender_flags[1..])
            .map(|(member, &(person, client))| {
                (
                    AgentStartTurnIntentV1 {
                        runtime: runtime.clone(),
                        turn_id: candidate.turn_id.clone(),
                        requested_at_ms: at_ms,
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
            &effect,
            &primary_member.queued.intent.input,
            primary_member.notice.as_ref(),
            primary_protected,
            primary_member.queued.intent.requested_at_ms,
            &secondary,
        )
        .await?;
        tx.commit()
            .await
            .map_err(|error| map_sqlx("prepare_queued_steer", error))?;
        return Ok(Some(AgentQueuedSteerV1 {
            effect,
            sent: any_sent,
        }));
    }
    let queued = candidate.queued;
    let mut intent = AgentStartTurnIntentV1 {
        runtime: runtime.clone(),
        turn_id: candidate.turn_id,
        requested_at_ms: at_ms,
        ..queued.intent.clone()
    };
    let taken =
        crate::child_result_notices::take_notice_on(&mut tx, session, &intent.client_message_id)
            .await?;
    let notice = match taken {
        Some((notice, text)) => {
            intent.input = text;
            Some(notice)
        }
        None => {
            crate::remote_message_notices::notice_on(&mut tx, session, &intent.client_message_id)
                .await?
                .filter(|notice| notice.kind != AgentNoticeKindV1::Unknown)
        }
    };
    // Read before the claim, which drops the mark of what a client sent.
    let (person, mut client) = sender_on(&mut tx, &queued.intent).await?;
    if !person
        && !client
        && original_unanswered_on(&mut tx, &binding.timeline_epoch, &intent).await?
    {
        intent.input = crate::agent_queue::with_possible_duplicate_note_for_body(
            notice.as_ref(),
            &intent.input,
        );
    }
    // A copy after a cut carries no mark of who sent its original. Marking it
    // while it waits would change its priority, so it is protected from here
    // on, like a client's. A notice of Dure's own is told again instead.
    if notice.is_none() {
        client |= given_again_on(&mut tx, &queued.intent).await?;
    }
    record_state_on(
        &mut tx,
        &binding,
        &queued.intent,
        AgentQueuedTurnStateV1::Dispatched,
        at_ms,
    )
    .await?;
    // Nobody waits for this steer's answer. What the conversation says of
    // an outcome nobody could confirm depends on who sent the input, so
    // that mark stays until the outcome is recorded (#4301).
    if client {
        crate::agent_sent_inputs::record_on(&mut tx, &queued.intent).await?;
    }
    let effect = record_steer_intent_on(&mut tx, &intent, notice.as_ref()).await?;
    tx.commit()
        .await
        .map_err(|error| map_sqlx("prepare_queued_steer", error))?;
    let sent = person || client;
    Ok(Some(AgentQueuedSteerV1 { effect, sent }))
}

/// The person's mark and whether to protect the input like a client send.
/// v0.3.84 removed the client mark on claim and wrote no owner.
pub(crate) async fn sender_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
) -> Result<(bool, bool), DomainStoreErrorV1> {
    sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM agent_person_inputs \
            WHERE interaction_session_id = ?1 AND client_message_id = ?2), \
         EXISTS(SELECT 1 FROM agent_sent_inputs \
            WHERE interaction_session_id = ?1 AND client_message_id = ?2) \
         OR EXISTS(SELECT 1 FROM agent_turn_effects \
            WHERE interaction_session_id = ?1 AND client_message_id = ?2 \
              AND state = 'prepared' AND json_extract(provider_receipt_json, '$.owner') IS NULL)",
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(intent.client_message_id.as_str())
    .fetch_one(connection)
    .await
    .map_err(|error| map_sqlx("read_queued_input_sender", error))
}

/// Whether `intent` is the copy of an input its provider took and a cut
/// turn left unread ([`requeue_unread_on`]).
pub(crate) async fn given_again_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
) -> Result<bool, DomainStoreErrorV1> {
    let Some(original) = dure_app::refused_steer_original_id(intent.client_message_id.as_str())
    else {
        return Ok(false);
    };
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_turn_effects \
            WHERE interaction_session_id = ?1 AND client_message_id = ?2 AND state = 'accepted')",
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(original)
    .fetch_one(connection)
    .await
    .map_err(|error| map_sqlx("read_input_given_again", error))
}

/// A drain keeps its sender marks until its outcome, even across a
/// restart. Direct input and a queued start have no drain.
pub(crate) async fn drain_sender_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
) -> Result<Option<bool>, DomainStoreErrorV1> {
    if drained_on(connection, binding, intent).await?.is_none() {
        return Ok(None);
    }
    let (person, client) = sender_on(connection, intent).await?;
    Ok(Some(person || client))
}

pub(crate) struct Candidate {
    queued: AgentQueuedTurnRecordV1,
    bucket: Waiting,
    turn_id: AgentTurnIdV1,
    order: &'static [Waiting],
    runtime: AgentProviderRuntimeFenceV1,
}

impl Candidate {
    /// Where this input stands in the same order the running turn takes
    /// inputs. None means it must wait for a new turn.
    pub(crate) async fn position_on(
        &self,
        connection: &mut SqliteConnection,
        message: &AgentClientMessageIdV1,
    ) -> Result<Option<i64>, DomainStoreErrorV1> {
        if self.queued.intent.client_message_id == *message {
            return Ok(Some(0));
        }
        let mut ahead = 0;
        for &waiting in self.order {
            let (total, found, position): (i64, Option<bool>, i64) =
                sqlx::query_as(sqlx::AssertSqlSafe(waiting.position()))
                    .bind(self.queued.intent.interaction_session_id.as_str())
                    .bind(&self.runtime.runtime_generation)
                    .bind(&self.runtime.provider_epoch)
                    .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                    .bind(dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE)
                    .bind(self.turn_id.as_str())
                    .bind(None::<i64>)
                    .bind(message.as_str())
                    .fetch_one(&mut *connection)
                    .await
                    .map_err(|error| map_sqlx("read_queued_steer_position", error))?;
            if found == Some(true) {
                return Ok(Some(ahead + position));
            }
            ahead += total;
        }
        Ok(None)
    }
}

async fn steerable_turn_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<(AgentTurnIdV1, bool)>, DomainStoreErrorV1> {
    let session = &binding.interaction_session_id;
    let Some(active) = active_turn_for_session(connection, binding).await? else {
        return Ok(None);
    };
    if crate::agent_queue::context::held(connection, session, true).await? {
        return Ok(None);
    }
    // Nothing joins a turn the person asked to stop (#3633).
    if crate::agent_turn_stop::asked_on(connection, binding, &active.turn_id).await? {
        return Ok(None);
    }
    let person_turn =
        crate::agent_person_inputs::turn_has_person_input_on(connection, session, &active.turn_id)
            .await?;
    Ok(Some((active.turn_id, person_turn)))
}

pub(crate) async fn next_retry_at_ms(
    pool: &SqlitePool,
    session: &AgentInteractionSessionIdV1,
    runtime: &AgentProviderRuntimeFenceV1,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|e| map_sqlx("next_queued_steer_retry", e))?;
    let binding = validate_current_runtime(&mut tx, session, runtime).await?;
    let Some((turn_id, person_turn)) = steerable_turn_on(&mut tx, &binding).await? else {
        return Ok(None);
    };
    sqlx::query_scalar(sqlx::AssertSqlSafe(next_retry_sql()))
        .bind(session.as_str())
        .bind(&runtime.runtime_generation)
        .bind(&runtime.provider_epoch)
        .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
        .bind(dure_app::AGENT_STEER_UNANSWERED_ERROR_CODE)
        .bind(turn_id.as_str())
        .bind(person_turn)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| map_sqlx("next_queued_steer_retry", e))
}

pub(crate) async fn candidate_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    at_ms: Option<i64>,
) -> Result<Option<Candidate>, DomainStoreErrorV1> {
    let Some((turn_id, person_turn)) = steerable_turn_on(connection, binding).await? else {
        return Ok(None);
    };
    let order = if person_turn { PERSON_TURN } else { ANY_TURN };
    let Some((bucket, source)) = first_on(
        connection,
        &binding.interaction_session_id,
        &binding.runtime,
        &turn_id,
        at_ms,
        order,
    )
    .await?
    else {
        return Ok(None);
    };
    let queued: AgentQueuedTurnRecordV1 =
        serde_json::from_str(&source).map_err(|error| serialization("queued steer", error))?;
    // A refused provider must be able to return these words to the queue.
    if requeued(&queued.intent).is_err() {
        return Ok(None);
    }
    Ok(Some(Candidate {
        queued,
        bucket,
        turn_id,
        order,
        runtime: binding.runtime.clone(),
    }))
}

pub(crate) fn can_requeue(intent: &AgentStartTurnIntentV1) -> bool {
    requeued(intent).is_ok()
}

fn requeued(intent: &AgentStartTurnIntentV1) -> Result<AgentStartTurnIntentV1, DomainStoreErrorV1> {
    let id = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(
        intent.client_message_id.as_str(),
    ))
    .map_err(|error| corrupt_identifier("requeued client_message_id", error))?;
    Ok(AgentStartTurnIntentV1 {
        turn_id: AgentTurnIdV1::new(id.as_str())
            .map_err(|error| corrupt_identifier("requeued turn_id", error))?,
        client_message_id: id,
        ..intent.clone()
    })
}

impl crate::SqliteDomainStore {
    /// Withdraws what turns hold of `original`, a message its sender deleted
    /// (#4937): the message itself, its edits, and a copy of either that a
    /// turn took from the queue. Nothing takes input back from a turn, but a
    /// turn gives it back: it waits again under its second ID when its
    /// provider refuses it, or ends without reading it. So each is left
    /// withdrawn under that second ID, and every give-back leaves such input
    /// alone ([`again_on`], [`requeue_refused_on`], [`requeue_busy_on`]).
    ///
    /// That record is the queue's alone. The input never waited there, and a
    /// reader of the timeline takes a queue row under a second ID for a
    /// steer its provider refused ([`dure_app::input_shown_once`]).
    ///
    /// The same write takes the message out of the notice of a cut turn that
    /// waits ([`leave_out_of_notices_on`]). True when such a notice changed:
    /// what the queue shows is other than before, maybe without a row.
    pub async fn withdraw_held_agent_input(
        &self,
        session: &AgentInteractionSessionIdV1,
        original: &AgentClientMessageIdV1,
        at_ms: i64,
    ) -> Result<bool, DomainStoreErrorV1> {
        let failed = |error| map_sqlx("withdraw_held_agent_input", error);
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(failed)?;
        let Some(binding) = binding_on(&mut tx, session).await? else {
            return Ok(false);
        };
        for effect in held_on(&mut tx, session, original).await? {
            // The notice of a cut turn that gives several messages again is
            // one input under a second ID, and this its first message. Left
            // withdrawn too, it goes on with the others' words once the
            // provider that is being given it gives it back
            // ([`leave_out_of_notices_on`], [`requeue_refused_on`]).
            // No second ID can be made of its own.
            let Ok(intent) = requeued(&effect.intent) else {
                continue;
            };
            let record = AgentQueuedTurnRecordV1 {
                intent,
                state: AgentQueuedTurnStateV1::Canceled,
                timeline_cursor: timeline_cursor_on(&mut tx, &binding).await?,
            };
            // What waits under it, or a turn took, stays as it is.
            sqlx::query(
                "INSERT INTO agent_queued_turns \
                 (interaction_session_id, client_message_id, queued_sequence, record_json) \
                 VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(interaction_session_id, client_message_id) DO NOTHING",
            )
            .bind(session.as_str())
            .bind(record.intent.client_message_id.as_str())
            .bind(record.timeline_cursor.sequence.max(1))
            .bind(
                serde_json::to_string(&record)
                    .map_err(|error| serialization("queued agent input", error))?,
            )
            .execute(&mut *tx)
            .await
            .map_err(failed)?;
        }
        let changed = leave_out_of_notices_on(&mut tx, &binding, Some(original), at_ms).await?;
        tx.commit().await.map_err(failed)?;
        Ok(changed)
    }
}

/// What turns hold of the message `original`, each under the ID a turn took
/// it by: the message itself, its edits, and a copy of either that a turn
/// took from the queue.
pub(crate) async fn held_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    original: &AgentClientMessageIdV1,
) -> Result<Vec<AgentTurnEffectReceiptV1>, DomainStoreErrorV1> {
    // Domain IDs cannot contain GLOB metacharacters.
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT client_message_id FROM agent_turn_effects WHERE interaction_session_id = ?1 \
         AND (client_message_id = ?2 OR client_message_id GLOB ?3 \
           OR client_message_id GLOB ?4)",
    )
    .bind(session.as_str())
    .bind(original.as_str())
    .bind(format!(
        "{}*",
        dure_app::refused_steer_queue_id(original.as_str())
    ))
    .bind(format!(
        "{}*",
        dure_app::edited_input_prefix(original.as_str())
    ))
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_held_agent_input", error))?;
    let mut held = Vec::with_capacity(ids.len());
    for id in ids {
        let id = AgentClientMessageIdV1::new(id)
            .map_err(|error| corrupt_identifier("held client_message_id", error))?;
        held.extend(turn_effect_on(connection, session, &id).await?);
    }
    Ok(held)
}

/// How many of a conversation's rows are read for the turn that a waiting
/// notice tells of: half of them before the row that the record of the
/// notice's first message names, the rest from there on. A notice is put
/// together from a turn that began and was cut within far fewer.
const NOTICE_TURN_ROWS: i64 = 256;

/// The notices of cut turns that wait in `binding`'s queue go on without the
/// messages that are withdrawn, and without `deleted` and its edits (#5005):
/// such a notice may wait under the second ID of `deleted` itself, where
/// nothing else can say that it is withdrawn.
///
/// A notice gives several messages again as one input
/// ([`dure_app::cut_notice_with_messages`]), under the second ID of the first
/// of them. It is put together again from the rows of its turn with the
/// messages that are left: the same input while its first message is left,
/// and else the input of the next one's second ID in the notice's place in
/// the queue, which leaves the ID it had withdrawn. Where none is left the
/// notice is withdrawn. All of that is one write, so the agent gets neither
/// both notices nor none.
///
/// A notice its provider is being given is past this, as input a turn took
/// is: it is asked again when that provider gives it back
/// ([`notice_waits_on`]), and its own second ID, withdrawn meanwhile, says
/// that its first message is gone. True when a notice changed.
///
/// A notice that could not be put together again, and still holds a message
/// that is gone, is withdrawn ([`withdraw_unreadable_on`], #5068).
///
/// These are two steps of the write they are part of, which they must not
/// undo: what fails in one is taken back to where that step began, and the
/// second is taken all the same.
async fn leave_out_of_notices_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    deleted: Option<&AgentClientMessageIdV1>,
    at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    step_begins_on(connection).await?;
    let together = put_together_again_on(connection, binding, deleted, at_ms).await;
    let (changed, settled) = step_ends_on(connection, together).await?;
    step_begins_on(connection).await?;
    let withdrawn = withdraw_unreadable_on(connection, binding, deleted, &settled, at_ms).await;
    Ok(step_ends_on(connection, withdrawn).await? || changed)
}

/// Begins a step of [`leave_out_of_notices_on`].
async fn step_begins_on(connection: &mut SqliteConnection) -> Result<(), DomainStoreErrorV1> {
    sqlx::query("SAVEPOINT waiting_notices")
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("leave_out_of_waiting_notice", error))?;
    Ok(())
}

/// Ends that step with what it did. What failed in it is taken back to where
/// the step began, and it did nothing.
async fn step_ends_on<T: Default>(
    connection: &mut SqliteConnection,
    step: Result<T, DomainStoreErrorV1>,
) -> Result<T, DomainStoreErrorV1> {
    let failed = |error| map_sqlx("leave_out_of_waiting_notice", error);
    if let Err(error) = &step {
        log::warn!("Left the notices of cut turns that wait as they are: {error:?}");
        sqlx::query("ROLLBACK TO waiting_notices")
            .execute(&mut *connection)
            .await
            .map_err(failed)?;
    }
    sqlx::query("RELEASE waiting_notices")
        .execute(&mut *connection)
        .await
        .map_err(failed)?;
    Ok(step.unwrap_or_default())
}

/// The notices of cut turns that wait in `session`'s queue and give several
/// messages again, in the queue's order. A record that cannot be read is
/// none of them, and neither is a notice its provider is being given.
async fn waiting_notices_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
) -> Result<Vec<AgentQueuedTurnRecordV1>, DomainStoreErrorV1> {
    let waiting: Vec<String> = sqlx::query_scalar(
        "SELECT record_json FROM agent_queued_turns \
         WHERE interaction_session_id = ?1 AND state = 'queued' ORDER BY queued_sequence",
    )
    .bind(session.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("leave_out_of_waiting_notice", error))?;
    let mut notices = Vec::new();
    for source in waiting {
        let Ok(kept) = serde_json::from_str::<AgentQueuedTurnRecordV1>(&source) else {
            continue;
        };
        let id = &kept.intent.client_message_id;
        if gives_several_again(&kept.intent)
            && turn_effect_on(connection, session, id).await?.is_none()
        {
            notices.push(kept);
        }
    }
    Ok(notices)
}

/// The first message of the notice that waits under `waits`. A steer of the
/// notice that its provider refused waits under a second ID of the notice's
/// own.
fn first_of(waits: &AgentClientMessageIdV1) -> &str {
    let mut first = waits.as_str();
    while let Some(of) = dure_app::refused_steer_original_id(first) {
        first = of;
    }
    first
}

/// Whether `message` of a waiting notice's turn is gone: it is `deleted` or
/// an edit of it, or withdrawn.
async fn gone_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    message: &AgentClientMessageIdV1,
    deleted: Option<&AgentClientMessageIdV1>,
) -> Result<bool, DomainStoreErrorV1> {
    let is_deleted = deleted.is_some_and(|deleted| {
        message == deleted || dure_app::is_edited_input_of(message.as_str(), deleted.as_str())
    });
    Ok(is_deleted || withdrawn_on(connection, session, message).await?)
}

/// What [`leave_out_of_notices_on`] does first, as writes of the caller's
/// own: a notice given back with its first message gone asks it so, as
/// nothing else says that any more. Whether a notice changed, and the IDs
/// under which a notice now waits that holds the messages its turn's rows
/// show as left, and no other.
async fn put_together_again_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    deleted: Option<&AgentClientMessageIdV1>,
    at_ms: i64,
) -> Result<(bool, Vec<AgentClientMessageIdV1>), DomainStoreErrorV1> {
    let failed = |error| map_sqlx("leave_out_of_waiting_notice", error);
    let session = &binding.interaction_session_id;
    let mut changed = false;
    let mut settled = Vec::new();
    for kept in waiting_notices_on(connection, session).await? {
        let waits = &kept.intent.client_message_id;
        let first = first_of(waits);
        // Its turn is read around its first message, however long the
        // conversation went on since the cut (#5068).
        let rows = sqlx::query(
            "SELECT timeline_epoch, sequence, item_id, turn_id, client_message_id, \
             provider_message_id, body_json, created_at_ms FROM agent_timeline_rows \
             WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence >= ( \
                 SELECT timeline_sequence - ?4 / 2 FROM agent_turn_effects \
                 WHERE interaction_session_id = ?1 AND client_message_id = ?3) \
             ORDER BY sequence LIMIT ?4",
        )
        .bind(session.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(first)
        .bind(NOTICE_TURN_ROWS)
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
        let rows: Result<Vec<_>, _> = rows.into_iter().map(timeline_row_from_row).collect();
        let Ok(rows) = rows else {
            continue;
        };
        // The cut it tells of: the newest whose turn held its first message.
        // What a provider wrote since is no text of that turn.
        let cuts = rows.iter().rev().filter(|row| {
            matches!(
                &row.item.body,
                AgentTimelineItemBodyV1::Lifecycle {
                    state: AgentTimelineLifecycleStateV1::TurnFailed,
                    detail: Some(detail),
                } if AgentTurnFailureReasonV1::from_token(detail)
                    == Some(AgentTurnFailureReasonV1::RuntimeReplaced)
            )
        });
        let Some(turn) = cuts
            .map(|cut| dure_app::cut_turn_only_messages(&rows, &[], &cut.item.item_id))
            .find(|turn| turn.iter().any(|(id, _)| id.as_str() == first))
        else {
            continue;
        };
        // What stands ahead of the notice's first message left the notice
        // before it took that message's second ID.
        let turn: Vec<_> = turn
            .into_iter()
            .skip_while(|(id, _)| id.as_str() != first)
            .collect();
        // The notice holds messages of that turn, in the turn's order.
        let held = dure_app::cut_notice_messages(&kept.intent.input);
        let mut sent = turn.iter();
        if !held
            .iter()
            .all(|message| sent.any(|(_, text)| text == message))
        {
            continue;
        }
        // Its first message was deleted while a provider was being given
        // the notice: that left the notice withdrawn under its own second ID.
        let first_gone = withdrawn_on(connection, session, waits).await?;
        let mut left = Vec::with_capacity(turn.len());
        for (id, text) in turn {
            let gone = (first_gone && id.as_str() == first)
                || gone_on(connection, session, id, deleted).await?;
            if !gone {
                left.push((id, text));
            }
        }
        // Each that is left is one the notice holds, in the notice's order.
        let mut rest = held.iter();
        if !left
            .iter()
            .all(|(_, text)| rest.any(|message| message == text))
        {
            continue;
        }
        if left.len() == held.len() {
            settled.push(waits.clone());
            continue;
        }
        let canceled = AgentQueuedTurnStateV1::Canceled;
        let Some((next, _)) = left.first() else {
            record_state_on(connection, binding, &kept.intent, canceled, at_ms).await?;
            changed = true;
            continue;
        };
        let texts: Vec<&str> = left.iter().map(|(_, text)| *text).collect();
        let input = dure_app::cut_notice_with_messages(&texts);
        if next.as_str() == first {
            // The same input says less: no row of the conversation changes.
            let record = AgentQueuedTurnRecordV1 {
                intent: AgentStartTurnIntentV1 {
                    input,
                    ..kept.intent.clone()
                },
                ..kept.clone()
            };
            sqlx::query(
                "UPDATE agent_queued_turns SET record_json = ?3 \
                 WHERE interaction_session_id = ?1 AND client_message_id = ?2",
            )
            .bind(session.as_str())
            .bind(waits.as_str())
            .bind(
                serde_json::to_string(&record)
                    .map_err(|error| serialization("queued agent input", error))?,
            )
            .execute(&mut *connection)
            .await
            .map_err(failed)?;
            settled.push(waits.clone());
            changed = true;
            continue;
        }
        let again = dure_app::refused_steer_queue_id(next.as_str());
        let (Ok(id), Ok(turn_id)) = (
            AgentClientMessageIdV1::new(again.as_str()),
            AgentTurnIdV1::new(again.as_str()),
        ) else {
            continue;
        };
        // Input kept under that ID stays as it is, and so does the notice.
        if receipt_on(connection, session, &id).await?.is_some()
            || turn_effect_on(connection, session, &id).await?.is_some()
        {
            continue;
        }
        let Some(place) = queue_place_on(connection, session, waits).await? else {
            continue;
        };
        let intent = AgentStartTurnIntentV1 {
            turn_id,
            client_message_id: id,
            input,
            ..kept.intent.clone()
        };
        record_state_on(connection, binding, &kept.intent, canceled, at_ms).await?;
        queue_at_on(connection, binding, &intent, place, at_ms).await?;
        copy_origin_on(connection, &kept.intent, &intent).await?;
        settled.push(intent.client_message_id);
        changed = true;
    }
    Ok((changed, settled))
}

/// Withdraws each notice that waits and still holds a message that is gone,
/// which [`put_together_again_on`] did not put together again (#5068): the
/// rows of its turn cannot be read, or no longer show the turn as the notice
/// has it, or the ID it would take is in use, or that step failed. The agent
/// is not given the words of a message that is gone. Each message that is
/// left reads as one of which nobody knows whether the agent has it
/// ([`crate::agent_timeline::leave_unconfirmed_on`]), so its sender decides
/// whether to send it again. True when a notice was withdrawn.
///
/// A notice under one of `settled` holds what its turn's rows show as left,
/// and stays. For any other the records of the turn's messages say what the
/// turn held from the notice's first message on, without a row: the messages
/// their provider acknowledged, on the runtime that the cut replaced. Such a
/// notice holds a message that is gone where one of those is gone, and it
/// either does not hold as many messages as are left or holds the words that
/// the record of one that is gone has. One whose first message has no record
/// stays as it is: nothing names the messages of its turn.
async fn withdraw_unreadable_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    deleted: Option<&AgentClientMessageIdV1>,
    settled: &[AgentClientMessageIdV1],
    at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let failed = |error| map_sqlx("withdraw_unreadable_notice", error);
    let session = &binding.interaction_session_id;
    let mut changed = false;
    for kept in waiting_notices_on(connection, session).await? {
        let waits = &kept.intent.client_message_id;
        if settled.contains(waits) {
            continue;
        }
        let first = first_of(waits);
        let turn: Vec<String> = sqlx::query_scalar(
            "SELECT held.client_message_id FROM agent_turn_effects AS began \
             JOIN agent_turn_effects AS held \
               ON held.interaction_session_id = began.interaction_session_id \
              AND held.runtime_generation = began.runtime_generation \
              AND held.turn_id = began.turn_id \
              AND held.timeline_sequence >= began.timeline_sequence \
              AND held.state = 'accepted' \
             WHERE began.interaction_session_id = ?1 AND began.client_message_id = ?2 \
             ORDER BY held.timeline_sequence",
        )
        .bind(session.as_str())
        .bind(first)
        .fetch_all(&mut *connection)
        .await
        .map_err(failed)?;
        let first_gone = withdrawn_on(connection, session, waits).await?;
        let holds = dure_app::cut_notice_messages(&kept.intent.input);
        let mut left = Vec::with_capacity(turn.len());
        // Whether it holds the words of a message that is gone, as the
        // record of that message has them.
        let mut holds_gone = false;
        for id in &turn {
            let id = AgentClientMessageIdV1::new(id.as_str())
                .map_err(|error| corrupt_identifier("held client_message_id", error))?;
            let gone = (first_gone && id.as_str() == first)
                || gone_on(connection, session, &id, deleted).await?;
            if !gone {
                left.push(id);
                continue;
            }
            let said = turn_effect_on(connection, session, &id).await?;
            holds_gone |= said.is_some_and(|said| holds.contains(&said.intent.input.as_str()));
        }
        // Nothing of it is gone, or it holds what is left already: as many
        // messages, and the words of none that is gone. The number alone
        // would pass a notice that went on without another message, one
        // whose record does not say that it is gone.
        if left.len() == turn.len() || (left.len() == holds.len() && !holds_gone) {
            continue;
        }
        // Withdrawn before any message reads as not confirmed: such a
        // message hides what waits under its second ID.
        let canceled = AgentQueuedTurnStateV1::Canceled;
        record_state_on(connection, binding, &kept.intent, canceled, at_ms).await?;
        if left.iter().any(|id| id.as_str() == first)
            && let Some(of) = dure_app::refused_steer_original_id(waits.as_str())
            && let Ok(of) = AgentClientMessageIdV1::new(of)
        {
            // A withdrawn record under its second ID says that the sender of
            // the first message took it back, which nobody did.
            take_back_fallback_on(connection, session, &of, at_ms).await?;
        }
        for id in &left {
            // What waits or ran under a message's own second ID says what
            // became of that message. The first one's is the notice's.
            let again = AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(id.as_str()));
            if id.as_str() != first
                && let Ok(again) = again
                && (receipt_on(connection, session, &again).await?.is_some()
                    || turn_effect_on(connection, session, &again).await?.is_some())
            {
                continue;
            }
            crate::agent_timeline::leave_unconfirmed_on(connection, binding, id, at_ms).await?;
        }
        changed = true;
    }
    Ok(changed)
}

/// `intent` comes to wait: queued, or given back by the provider that was
/// being given it, which is a start that a cloud thread gave back or a steer
/// its provider refused. Where it is the notice of a cut turn that gives
/// several messages again, it goes on without those withdrawn since it was
/// put together ([`leave_out_of_notices_on`]). True when it changed.
pub(crate) async fn notice_waits_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    if !gives_several_again(intent) {
        return Ok(false);
    }
    leave_out_of_notices_on(connection, binding, None, at_ms).await
}

/// Whether `intent` is the notice of a cut turn that gives several messages
/// again: one input, under the second ID of the first of them.
fn gives_several_again(intent: &AgentStartTurnIntentV1) -> bool {
    dure_app::refused_steer_original_id(intent.client_message_id.as_str()).is_some()
        && dure_app::cut_notice_messages(&intent.input).len() >= 2
}

/// Whether the input that would wait again for `message` is withdrawn: its
/// sender took it back from the queue, or deleted the message while a turn
/// held it ([`crate::SqliteDomainStore::withdraw_held_agent_input`]).
async fn withdrawn_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    message: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    let again = dure_app::refused_steer_queue_id(message.as_str());
    let Ok(again) = AgentClientMessageIdV1::new(again) else {
        return Ok(false);
    };
    let record = receipt_on(connection, session, &again).await?;
    Ok(record.is_some_and(|record| record.state == AgentQueuedTurnStateV1::Canceled))
}

/// Gives back the provisional claim on `intent`, which waits on in its place.
pub(crate) async fn release_reservation_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let session = &intent.interaction_session_id;
    let id = &intent.client_message_id;
    sqlx::query(
        "DELETE FROM agent_turn_effects WHERE interaction_session_id = ?1 \
             AND client_message_id = ?2 AND state = 'prepared'",
    )
    .bind(session.as_str())
    .bind(id.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("release_busy_input", error))?;
    notice_waits_on(connection, binding, intent, at_ms).await?;
    Ok(())
}

/// A definite refusal moves the input to its second ID once, in the
/// transaction completing the attempt. Further refusals release only the
/// provisional claim, without appending rows on every retry.
pub(crate) async fn requeue_busy_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    effect: &AgentTurnEffectReceiptV1,
    at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let intent = &effect.intent;
    let session = &intent.interaction_session_id;
    let id = &intent.client_message_id;
    let existing = receipt_on(connection, session, id).await?;
    if existing.is_some() && dure_app::refused_steer_original_id(id.as_str()).is_some() {
        release_reservation_on(connection, binding, intent, at_ms).await?;
        return Ok(true);
    }
    let queued = requeued(intent)?;
    let place = queue_place_on(connection, session, id)
        .await?
        .unwrap_or(effect.timeline_cursor.sequence.max(1));
    let body = crate::agent_queue::confirm_dispatch_on(connection, binding, intent, at_ms).await?;
    // Its sender deleted the message while this start held it (#4937): the
    // start ends here, and nothing waits in its place.
    if withdrawn_on(connection, session, id).await? {
        return Ok(false);
    }
    queue_at_on(connection, binding, &queued, place, at_ms).await?;
    copy_origin_on(connection, intent, &queued).await?;
    if let AgentTimelineItemBodyV1::Notice { notice, .. } = body {
        keep_notice_on(connection, id, &queued, &notice, at_ms).await?;
        if notice.kind == AgentNoticeKindV1::ChildResults {
            crate::remote_message_notices::put_on(
                connection,
                session,
                &queued.client_message_id,
                &notice,
            )
            .await?;
        }
    }
    Ok(false)
}

async fn copy_origin_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
    queued: &AgentStartTurnIntentV1,
) -> Result<(), DomainStoreErrorV1> {
    let person: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_person_inputs \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2)",
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(intent.client_message_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_queued_input_origin", error))?;
    crate::agent_person_inputs::record_on(
        connection,
        queued,
        person.then_some(AgentInputOriginV1::Person),
    )
    .await?;
    Ok(())
}

async fn copy_sent_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
    queued: &AgentStartTurnIntentV1,
) -> Result<(), DomainStoreErrorV1> {
    let sent: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_sent_inputs \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2)",
    )
    .bind(intent.interaction_session_id.as_str())
    .bind(intent.client_message_id.as_str())
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_queued_input_sent", error))?;
    if sent {
        crate::agent_sent_inputs::record_on(connection, queued).await?;
    }
    Ok(())
}

pub(crate) async fn is_drained_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
) -> Result<bool, DomainStoreErrorV1> {
    Ok(drained_on(connection, binding, intent).await?.is_some())
}

/// The queue's record of `intent` when a running turn claimed it there and
/// it joined that turn: a drain. `None` for input given to a turn directly,
/// and for input that began a turn of its own.
async fn drained_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    intent: &AgentStartTurnIntentV1,
) -> Result<Option<AgentQueuedTurnRecordV1>, DomainStoreErrorV1> {
    let Some(queued) = receipt_on(
        connection,
        &intent.interaction_session_id,
        &intent.client_message_id,
    )
    .await?
    else {
        return Ok(None);
    };
    if queued.state != AgentQueuedTurnStateV1::Dispatched {
        return Ok(None);
    }
    // A caller may choose the same turn ID as the active turn. Its start
    // row, rather than an ID comparison, says whether this was a new turn.
    let started = crate::agent_timeline::has_turn_started_on(connection, binding, intent).await?;
    Ok((!started).then_some(queued))
}

/// Original single-message payload, optional notice, and original enqueue time
/// carried by a member of a refused or unanswered combined batch so requeue
/// restores each member individually.
pub(crate) struct RefusedBatchMember<'a> {
    pub(crate) original_input: Option<&'a str>,
    pub(crate) notice: Option<&'a AgentNoticeV1>,
    pub(crate) requested_at_ms: Option<i64>,
    pub(crate) sent: bool,
}

/// Finishes a refused drain in the effect-completion transaction. A crash
/// cannot leave input dispatched but with nowhere to retry it.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn requeue_refused_on(
    connection: &mut SqliteConnection,
    background: bool,
    binding: &AgentInteractionBindingV1,
    effect: &AgentTurnEffectReceiptV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    requeue_refused_item_on(connection, background, binding, effect, at_ms, None).await
}

pub(crate) async fn requeue_refused_item_on(
    connection: &mut SqliteConnection,
    background: bool,
    binding: &AgentInteractionBindingV1,
    effect: &AgentTurnEffectReceiptV1,
    at_ms: i64,
    batch_member: Option<RefusedBatchMember<'_>>,
) -> Result<(), DomainStoreErrorV1> {
    let intent = &effect.intent;
    let queued = if background {
        receipt_on(
            connection,
            &intent.interaction_session_id,
            &intent.client_message_id,
        )
        .await?
    } else {
        drained_on(connection, binding, intent).await?
    };
    let requested_at_ms = match queued {
        Some(queued) => queued.intent.requested_at_ms,
        None if background => batch_member
            .as_ref()
            .and_then(|member| member.requested_at_ms)
            .unwrap_or(intent.requested_at_ms),
        None => return Ok(()),
    };
    // It has waited since it was first queued.
    let mut queued = AgentStartTurnIntentV1 {
        requested_at_ms,
        ..requeued(intent)?
    };
    if let Some(original_input) = batch_member
        .as_ref()
        .and_then(|member| member.original_input)
    {
        queued.input = original_input.to_owned();
    }
    let session = &queued.interaction_session_id;
    let kept = receipt_on(connection, session, &queued.client_message_id).await?;
    // The notice of a cut turn that gives several messages again was left
    // withdrawn here for its first message, deleted while the provider was
    // being given it. It waits again for the others' words, and goes on
    // without that message below.
    let first_gone = gives_several_again(intent)
        && kept
            .as_ref()
            .is_some_and(|kept| kept.state == AgentQueuedTurnStateV1::Canceled);
    if kept.is_some() && !first_gone {
        return Ok(());
    }
    if first_gone {
        // That record never waited: the notice takes a place of its own.
        sqlx::query(
            "DELETE FROM agent_queued_turns \
             WHERE interaction_session_id = ?1 AND client_message_id = ?2",
        )
        .bind(session.as_str())
        .bind(queued.client_message_id.as_str())
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("requeue_refused_notice", error))?;
    }
    record_state_on(
        connection,
        binding,
        &queued,
        AgentQueuedTurnStateV1::Queued,
        at_ms,
    )
    .await?;
    copy_origin_on(connection, intent, &queued).await?;
    if !given_again_on(connection, intent).await? {
        if batch_member.as_ref().is_some_and(|member| member.sent) {
            crate::agent_sent_inputs::record_on(connection, &queued).await?;
        } else {
            copy_sent_on(connection, intent, &queued).await?;
        }
    }
    if let Some(member) = batch_member {
        if let Some(notice) = member.notice {
            keep_notice_on(
                connection,
                &intent.client_message_id,
                &queued,
                notice,
                at_ms,
            )
            .await?;
        }
    } else {
        let body: String = sqlx::query_scalar(
            "SELECT body_json FROM agent_timeline_rows \
             WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence = ?3",
        )
        .bind(intent.interaction_session_id.as_str())
        .bind(effect.timeline_cursor.epoch.as_str())
        .bind(effect.timeline_cursor.sequence)
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_refused_steer_notice", error))?;
        let body: AgentTimelineItemBodyV1 = serde_json::from_str(&body)
            .map_err(|error| serialization("refused steer notice", error))?;
        if let AgentTimelineItemBodyV1::Notice { notice, .. } = body {
            keep_notice_on(
                connection,
                &intent.client_message_id,
                &queued,
                &notice,
                at_ms,
            )
            .await?;
        }
    }
    if first_gone {
        let first = AgentClientMessageIdV1::new(first_of(&intent.client_message_id))
            .map_err(|error| corrupt_identifier("requeued client_message_id", error))?;
        // The record that said so gave its place to the notice: what fails
        // here fails this write, which leaves that record where it was.
        let first = Some(&first);
        let (_, settled) = put_together_again_on(connection, binding, first, at_ms).await?;
        withdraw_unreadable_on(connection, binding, first, &settled, at_ms).await?;
    } else {
        notice_waits_on(connection, binding, &queued, at_ms).await?;
    }
    Ok(())
}

/// Takes back an unrun fallback copy (`<original>-queued`) of an input whose
/// provider's own event stream later confirmed acceptance on the same runtime
/// (#4301), or the notice of a cut turn that was withdrawn while the message
/// it waited under is left ([`withdraw_unreadable_on`]). Both `queued` and
/// already-`canceled` copies (from an older backend, or that notice) are
/// removed so they cannot resurface as a refused steer or withdrawal; a copy
/// already `dispatched` into a turn is left intact. Returns whether a copy
/// was removed.
pub(crate) async fn take_back_fallback_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    original: &AgentClientMessageIdV1,
    at_ms: i64,
) -> Result<bool, DomainStoreErrorV1> {
    let Ok(fallback) =
        AgentClientMessageIdV1::new(dure_app::refused_steer_queue_id(original.as_str()))
    else {
        return Ok(false);
    };
    let Some(queued) = receipt_on(connection, session, &fallback).await? else {
        return Ok(false);
    };
    if queued.state == AgentQueuedTurnStateV1::Dispatched {
        return Ok(false);
    }
    sqlx::query(
        "DELETE FROM agent_queued_turns \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2 \
           AND state IN ('queued', 'canceled')",
    )
    .bind(session.as_str())
    .bind(fallback.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("take_back_queued_fallback", error))?;
    crate::remote_message_notices::drop_on(connection, session, &fallback).await?;
    crate::agent_sent_inputs::drop_on(connection, &queued.intent).await?;
    crate::agent_person_inputs::drop_on(connection, session, &fallback).await?;
    crate::child_result_refused::requeue_on(connection, session, &fallback, original, at_ms)
        .await?;
    Ok(true)
}

/// Keeps `queued`, the input that waits again for `first`, the notice of
/// Dure's own that `first` was, so the turn that takes it records that
/// notice and the queue shows it as one. A notice of children's outcomes
/// keeps the words it had: the outcomes it gave stay heard, now under
/// `queued`. Any other notice waits beside its input. A kind this build
/// does not know waits as the input it is.
async fn keep_notice_on(
    connection: &mut SqliteConnection,
    first: &AgentClientMessageIdV1,
    queued: &AgentStartTurnIntentV1,
    notice: &AgentNoticeV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let session = &queued.interaction_session_id;
    let input = &queued.client_message_id;
    match notice.kind {
        AgentNoticeKindV1::ChildResults => {
            crate::child_result_refused::requeue_on(connection, session, first, input, at_ms)
                .await?;
            crate::child_result_notices::refresh_input_on(
                connection,
                session,
                input,
                Some((first, notice)),
                at_ms,
            )
            .await
        }
        AgentNoticeKindV1::RemoteMessage
        | AgentNoticeKindV1::AccountMove
        | AgentNoticeKindV1::LostAnswer
        | AgentNoticeKindV1::CutTurn => {
            crate::remote_message_notices::put_on(connection, session, input, notice).await
        }
        AgentNoticeKindV1::Unknown => Ok(()),
    }
}

/// How many rows of a cut turn are read for what it held. A turn that holds
/// only messages has a few rows of Dure's own for each and one for each input
/// queued behind them. The messages of a longer one are not given again.
const CUT_TURN_ROWS: usize = 256;

/// Finishes a turn its runtime's replacement cut, in the replacement's
/// transaction: the messages its provider's process ended without reading,
/// the one that began the turn and those steered into it since, wait again
/// under their second IDs (#3633), so a stop between the cut and the queue
/// can neither lose one nor give it twice. Each waits where the conversation
/// admitted it, so in the order they were sent and ahead of input queued
/// behind them, and as Dure's delivery: without the mark of the person's own
/// message, so what they did since they wrote it, such as pausing a goal,
/// stands, and other input may join the turn it begins. A notice of Dure's
/// own among them waits as that notice ([`keep_notice_on`]).
///
/// What cannot be read of the turn is no proof that its messages went
/// unread, and no reason for the replacement to fail: they are left as they
/// are, like those [`unread_on`] does not name. The control plane tells the
/// agent of a cut that still ends its conversation
/// (`continuation/cut_turn.rs`).
pub(crate) async fn requeue_unread_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    cut: &CutTurn,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let Ok(unread) = unread_on(connection, binding, cut).await else {
        return Ok(());
    };
    for Unread {
        first,
        queued,
        place,
        notice,
    } in unread
    {
        let queued = AgentStartTurnIntentV1 {
            requested_at_ms: at_ms,
            ..queued
        };
        queue_at_on(connection, binding, &queued, place, at_ms).await?;
        if let Some(notice) = notice {
            keep_notice_on(connection, &first, &queued, &notice, at_ms).await?;
        }
    }
    Ok(())
}

/// A message a cut turn left unread, as it waits again.
struct Unread {
    /// The ID it had in that turn.
    first: AgentClientMessageIdV1,
    /// The input that waits again for it.
    queued: AgentStartTurnIntentV1,
    /// Its place in the queue ([`again_on`]).
    place: i64,
    /// The notice of Dure's own it is, as its row in that turn says.
    notice: Option<AgentNoticeV1>,
}

/// The messages `cut` left unread, oldest first, each as the input that
/// waits again for it, with its place in the queue ([`again_on`]) and the
/// notice of Dure's own it is, when it is one. None of a
/// turn that held anything else, or no exit status of its provider's process
/// ([`dure_app::cut_turn_unread_messages`]), and none while a runtime
/// transition replaces the runtime, as a Resume after the person's Stop or a
/// move to another account does: what the person or the agent chose, which
/// this never undoes. None either where the message that began the turn is
/// not given again: what followed a message is not given without it. A
/// message its sender withdrew is left out alone, as one deleted while the
/// turn held it is (#4937), and the next stands in its place.
async fn unread_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    cut: &CutTurn,
) -> Result<Vec<Unread>, DomainStoreErrorV1> {
    let session = &binding.interaction_session_id;
    if active_transition_on(connection, &binding.agent_id)
        .await?
        .is_some()
    {
        return Ok(Vec::new());
    }
    let rows = turn_rows_on(connection, binding, cut.started_sequence).await?;
    if rows.len() > CUT_TURN_ROWS {
        return Ok(Vec::new());
    }
    let mut unread = Vec::new();
    for message in dure_app::cut_turn_unread_messages(&rows, &cut.failure) {
        let Some((queued, place)) = again_on(connection, session, message).await? else {
            // What followed a message is not given without it, unless its
            // sender withdrew it. The notice of a cut turn that gives several
            // messages again is not withdrawn with its first message: its
            // own second ID then says only that this message is gone
            // ([`leave_out_of_notices_on`]).
            if unread.is_empty() {
                let notice = turn_effect_on(connection, session, message)
                    .await?
                    .is_some_and(|effect| gives_several_again(&effect.intent));
                if notice || !withdrawn_on(connection, session, message).await? {
                    break;
                }
            }
            continue;
        };
        unread.push(Unread {
            first: message.clone(),
            queued,
            place,
            notice: rows.iter().find_map(|row| match &row.item.body {
                AgentTimelineItemBodyV1::Notice { notice, .. }
                    if row.item.client_message_id.as_ref() == Some(message) =>
                {
                    Some(notice.clone())
                }
                _ => None,
            }),
        });
    }
    Ok(unread)
}

/// The old agent may never resume. Apply the cut-turn evidence to its
/// open turn without closing it or requeuing the person's own messages.
pub(crate) async fn stopped_unread_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<Vec<AgentClientMessageIdV1>, DomainStoreErrorV1> {
    use crate::agent_timeline::{OPEN_TURNS_SQL, provider_process_ended_on};
    let session = &binding.interaction_session_id;
    if !provider_process_ended_on(connection, binding).await?
        || active_transition_on(connection, &binding.agent_id)
            .await?
            .is_some()
        || sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM agent_timeline_live_text WHERE interaction_session_id=?1)",
        )
        .bind(session.as_str())
        .fetch_one(&mut *connection)
        .await
        .map_err(|e| map_sqlx("read_unread_message", e))?
    {
        return Ok(Vec::new());
    }
    let open = sqlx::query_as::<_, (Option<String>, String, i64)>(OPEN_TURNS_SQL)
        .bind(session.as_str())
        .bind(binding.timeline_epoch.as_str())
        .fetch_all(&mut *connection)
        .await
        .map_err(|e| map_sqlx("read_unread_message", e))?;
    let Some((_, first, sequence)) = open.first() else {
        return Ok(Vec::new());
    };
    for (turn, message, _) in &open {
        if message != first {
            return Ok(Vec::new());
        }
        if let Some(turn) = turn {
            let turn = AgentTurnIdV1::new(turn).map_err(|e| corrupt_identifier("turn_id", e))?;
            if crate::agent_turn_stop::asked_on(connection, binding, &turn).await? {
                return Ok(Vec::new());
            }
        }
    }
    let rows = turn_rows_on(connection, binding, *sequence).await?;
    let mut unread = Vec::new();
    if rows.len() <= CUT_TURN_ROWS {
        for message in dure_app::stopped_turn_unread_messages(&rows) {
            if again_on(connection, session, message).await?.is_some() {
                unread.push(message.clone());
            }
        }
    }
    Ok(unread)
}

/// The rows from `started_sequence` on, one more than a cut turn may hold.
async fn turn_rows_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    started_sequence: i64,
) -> Result<Vec<AgentTimelineRowV1>, DomainStoreErrorV1> {
    sqlx::query(
        "SELECT timeline_epoch, sequence, item_id, turn_id, client_message_id, \
         provider_message_id, body_json, created_at_ms FROM agent_timeline_rows \
         WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 AND sequence >= ?3 \
         ORDER BY sequence LIMIT ?4",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(started_sequence)
    .bind(CUT_TURN_ROWS as i64 + 1)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_unread_message", error))?
    .into_iter()
    .map(timeline_row_from_row)
    .collect()
}

/// Whether the provider's process ended without reading `message`, which
/// began the turn at `started_sequence`, as its rows say
/// ([`dure_app::cut_turn_unread_messages`]).
pub(crate) async fn ended_unread_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    started_sequence: i64,
    message: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    // Most turns ended well or still run: their rows are not read.
    let mut failure = None;
    for state in ["turn_failed", "turn_canceled"] {
        let ended: Option<String> = sqlx::query_scalar(
            "SELECT item_id FROM agent_timeline_rows INDEXED BY agent_timeline_rows_lifecycle \
             WHERE interaction_session_id = ?1 AND timeline_epoch = ?2 \
               AND body_type = 'lifecycle' AND lifecycle_state = ?3 AND sequence > ?4 \
               AND client_message_id = ?5 \
             ORDER BY sequence LIMIT 1",
        )
        .bind(binding.interaction_session_id.as_str())
        .bind(binding.timeline_epoch.as_str())
        .bind(state)
        .bind(started_sequence)
        .bind(message.as_str())
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_unread_message", error))?;
        failure = failure.or(ended);
    }
    let Some(failure) = failure else {
        return Ok(false);
    };
    let failure = AgentTimelineItemIdV1::new(failure)
        .map_err(|error| corrupt_identifier("item_id", error))?;
    let rows = turn_rows_on(connection, binding, started_sequence).await?;
    Ok(dure_app::cut_turn_unread_messages(&rows, &failure).contains(&message))
}

/// `message`, which a cut turn left unread, as the input that waits again
/// for it and its place in the queue: where the conversation admitted it, in
/// its queue or in the turn. `None` for a message that is not given again:
///
/// - Its provider never acknowledged it. Its sender was not told that it was
///   delivered, and an input whose acknowledgement was lost is never sent
///   again by itself ([`dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE`]).
/// - It waited under a second ID before, as a refused steer or as a message
///   given again, or waits under one now. A provider that ends on a message
///   each time would otherwise be given it for ever.
/// - Its sender deleted it while a turn held it, which left it withdrawn
///   under its second ID
///   ([`crate::SqliteDomainStore::withdraw_held_agent_input`]).
async fn again_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    message: &AgentClientMessageIdV1,
) -> Result<Option<(AgentStartTurnIntentV1, i64)>, DomainStoreErrorV1> {
    if dure_app::refused_steer_original_id(message.as_str()).is_some() {
        return Ok(None);
    }
    let Some(effect) = turn_effect_on(connection, session, message)
        .await?
        .filter(|effect| effect.state == dure_app::AgentTurnEffectStateV1::Accepted)
    else {
        return Ok(None);
    };
    // No second ID can be made of its own.
    let Ok(queued) = requeued(&effect.intent) else {
        return Ok(None);
    };
    if receipt_on(connection, session, &queued.client_message_id)
        .await?
        .is_some()
    {
        return Ok(None);
    }
    let place = queue_place_on(connection, session, message).await?;
    Ok(Some((
        queued,
        place.unwrap_or(effect.timeline_cursor.sequence),
    )))
}

async fn queue_place_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    message: &AgentClientMessageIdV1,
) -> Result<Option<i64>, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT queued_sequence FROM agent_queued_turns \
         WHERE interaction_session_id = ?1 AND client_message_id = ?2",
    )
    .bind(session.as_str())
    .bind(message.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_unread_message", error))
}
