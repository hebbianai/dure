use dure_app::{
    AGENT_PROMPT_STATE_EVIDENCE_KIND_V1, AgentCancelQueuedTurnV1, AgentClientMessageIdV1,
    AgentEnqueuedTurnV1, AgentIdV1, AgentInputInspectionV1, AgentInputOriginV1,
    AgentInputReceiptV1, AgentInputTakeUpV1, AgentInteractionBindingV1, AgentInteractionProfileV1,
    AgentInteractionSessionIdV1, AgentNoticeKindV1, AgentPromptStateV1,
    AgentProviderRuntimeFenceV1, AgentQueueHoldReasonV1, AgentQueuedInputPageV1,
    AgentQueuedInputV1, AgentQueuedTurnRecordV1, AgentQueuedTurnStateV1, AgentQueuedTurnStore,
    AgentRuntimeSelectionV1, AgentStartTurnIntentV1, AgentTimelineItemBodyV1,
    AgentTimelineItemDraftV1, AgentTimelineItemIdV1, AgentTurnEffectReceiptV1, DomainStoreErrorV1,
    DomainStoreFuture, parse_prompt_state,
};
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};

use crate::SqliteDomainStore;
use crate::agent_runtime_transition::{active_transition_on, selection_on};
use crate::agent_timeline::{
    active_turn_for_session, append_item_on, binding_for_agent_on, binding_on, pending_for_runtime,
    record_turn_intent_on, record_turn_intent_with_body_on, required_binding, timeline_cursor_on,
    turn_effect_on, validate_current_runtime,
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

pub(crate) fn next_input_sql() -> String {
    let eligible = not_unconfirmed_fallback_sql(2);
    format!(
        "SELECT queued.record_json FROM agent_queued_turns AS queued \
        WHERE queued.interaction_session_id = ?1 AND queued.state = 'queued' \
          AND {eligible} ORDER BY queued.queued_sequence LIMIT 1"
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

impl SqliteDomainStore {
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

/// How many characters of queued input a page shows (`substr` counts
/// characters).
const PREVIEW_CHARS: usize = 512;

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
        "SELECT client_message_id, queued_sequence, substr(json_extract(record_json, '$.intent.input'), 1, ?3) AS preview \
         FROM agent_queued_turns AS queued WHERE interaction_session_id = ?1 AND state = 'queued' AND queued_sequence > ?2 \
         AND {eligible} ORDER BY queued_sequence LIMIT 65",
    )))
    .bind(session.as_str()).bind(after_sequence).bind(PREVIEW_CHARS as i64)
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
                Some((notice, text)) => (
                    Some(notice.clone()),
                    text.chars().take(PREVIEW_CHARS).collect(),
                ),
                None => (
                    from_remote.get(&client_message_id).cloned(),
                    row.try_get("preview")
                        .map_err(|error| map_sqlx("read_queued_turns", error))?,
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
            input.preview = text.chars().take(PREVIEW_CHARS).collect();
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
    let token = match state {
        AgentQueuedTurnStateV1::Queued => "queued",
        AgentQueuedTurnStateV1::Dispatched => "dispatched",
        AgentQueuedTurnStateV1::Canceled => "canceled",
    };
    let identity = format!(
        "{}:{}",
        intent.interaction_session_id, intent.client_message_id
    );
    append_item_on(
        connection,
        binding,
        &AgentTimelineItemDraftV1 {
            item_id: AgentTimelineItemIdV1::new(format!(
                "input-{token}-{:x}",
                Sha256::digest(identity)
            ))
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
        .bind(receipt.timeline_cursor.sequence).bind(encode(&receipt)?)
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
    }
    Ok(receipt)
}

/// The shared readiness gate between `prepare_queued_agent_turn`,
/// `enqueue_agent_turn_with_hold_reason`, and `inspect_agent_input_details`:
/// returns why the conversation cannot start a queued turn right now.
async fn queue_dispatch_blocker_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
) -> Result<Option<AgentQueueHoldReasonV1>, DomainStoreErrorV1> {
    if let Some(active) = active_turn_for_session(connection, binding).await? {
        return Ok(Some(AgentQueueHoldReasonV1::ActiveTurn {
            turn_id: active.turn_id,
        }));
    }
    let pending = pending_for_runtime(
        connection,
        &binding.interaction_session_id,
        &binding.runtime,
    )
    .await?;
    if !pending.is_empty() {
        return Ok(Some(AgentQueueHoldReasonV1::PendingInteraction {
            count: pending.len() as u64,
        }));
    }
    Ok(None)
}

async fn queue_hold_reason_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    message: &AgentClientMessageIdV1,
) -> Result<Option<AgentQueueHoldReasonV1>, DomainStoreErrorV1> {
    if let Some(blocker) = queue_dispatch_blocker_on(connection, binding).await? {
        return Ok(Some(blocker));
    }
    let eligible = not_unconfirmed_fallback_sql(3);
    let earlier: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM agent_queued_turns AS queued \
         WHERE queued.interaction_session_id = ?1 \
           AND queued.state = 'queued' \
           AND queued.queued_sequence < ( \
               SELECT queued_sequence FROM agent_queued_turns \
               WHERE interaction_session_id = ?1 AND client_message_id = ?2 \
           ) \
           AND {eligible}"
    )))
    .bind(binding.interaction_session_id.as_str())
    .bind(message.as_str())
    .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_queued_turn_hold_reason", error))?;
    Ok(
        (earlier > 0).then_some(AgentQueueHoldReasonV1::EarlierQueuedInputs {
            count: earlier as u64,
        }),
    )
}

async fn input_take_up_on(
    connection: &mut SqliteConnection,
    binding: &AgentInteractionBindingV1,
    receipt: &AgentInputReceiptV1,
) -> Result<Option<AgentInputTakeUpV1>, DomainStoreErrorV1> {
    let delivered = match receipt {
        AgentInputReceiptV1::Turn { .. } => true,
        AgentInputReceiptV1::Queued { receipt } => {
            receipt.state == AgentQueuedTurnStateV1::Dispatched
        }
    };
    if !delivered {
        return Ok(None);
    }
    let intent = receipt.intent();
    let body_json: Option<String> = sqlx::query_scalar(
        "SELECT body_json FROM agent_timeline_rows \
         WHERE interaction_session_id = ?1 \
           AND timeline_epoch = ?2 \
           AND client_message_id = ?3 \
           AND body_type = 'provider_evidence' \
           AND json_extract(body_json, '$.kind') = ?4 \
         ORDER BY sequence DESC LIMIT 1",
    )
    .bind(binding.interaction_session_id.as_str())
    .bind(binding.timeline_epoch.as_str())
    .bind(intent.client_message_id.as_str())
    .bind(AGENT_PROMPT_STATE_EVIDENCE_KIND_V1)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_input_prompt_state", error))?;
    let Some(body_json) = body_json else {
        return Ok(Some(AgentInputTakeUpV1::Unknown));
    };
    let body: AgentTimelineItemBodyV1 = serde_json::from_str(&body_json)
        .map_err(|error| serialization("prompt state evidence", error))?;
    let state = match body {
        AgentTimelineItemBodyV1::ProviderEvidence { value, .. } => parse_prompt_state(&value),
        _ => None,
    };
    let take_up = match state {
        Some(AgentPromptStateV1::Started) => AgentInputTakeUpV1::Started,
        Some(AgentPromptStateV1::Canceled) => AgentInputTakeUpV1::Canceled,
        Some(AgentPromptStateV1::Waiting) => {
            // A prompt whose turn ended waits for nothing (matches `waiting_prompts`).
            let turn_active = active_turn_for_session(connection, binding)
                .await?
                .is_some_and(|active| active.turn_id == intent.turn_id);
            if turn_active {
                AgentInputTakeUpV1::Waiting
            } else {
                AgentInputTakeUpV1::Unknown
            }
        }
        None => AgentInputTakeUpV1::Unknown,
    };
    Ok(Some(take_up))
}

impl AgentQueuedTurnStore for SqliteDomainStore {
    fn prepare_queued_agent_steer<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        dispatched_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>> {
        Box::pin(crate::agent_queued_steer::prepare(
            &self.pool,
            session,
            runtime,
            dispatched_at_ms,
        ))
    }

    fn inspect_agent_input<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        message: &'a AgentClientMessageIdV1,
    ) -> DomainStoreFuture<'a, Option<AgentInputReceiptV1>> {
        Box::pin(async move {
            Ok(self
                .inspect_agent_input_details(session, message)
                .await?
                .input)
        })
    }

    fn inspect_agent_input_details<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        message: &'a AgentClientMessageIdV1,
    ) -> DomainStoreFuture<'a, AgentInputInspectionV1> {
        Box::pin(async move {
            let mut tx = self
                .pool
                .begin()
                .await
                .map_err(|error| map_sqlx("inspect_agent_input", error))?;
            let binding = required_binding(&mut tx, session).await?;
            let input = if let Some(mut receipt) = receipt_on(&mut tx, session, message).await? {
                // Dure's notice that waits says what waits in it now.
                if receipt.state == AgentQueuedTurnStateV1::Queued {
                    receipt.intent =
                        crate::child_result_notices::as_it_reads_on(&mut tx, receipt.intent)
                            .await?;
                }
                Some(AgentInputReceiptV1::Queued { receipt })
            } else {
                turn_effect_on(&mut tx, session, message)
                    .await?
                    .map(|receipt| AgentInputReceiptV1::Turn { receipt })
            };
            let hold_reason = match &input {
                Some(AgentInputReceiptV1::Queued { receipt })
                    if receipt.state == AgentQueuedTurnStateV1::Queued =>
                {
                    queue_hold_reason_on(&mut tx, &binding, message).await?
                }
                _ => None,
            };
            let take_up = match &input {
                Some(receipt) => input_take_up_on(&mut tx, &binding, receipt).await?,
                None => None,
            };
            tx.commit()
                .await
                .map_err(|error| map_sqlx("inspect_agent_input", error))?;
            Ok(AgentInputInspectionV1 {
                input,
                hold_reason,
                take_up,
            })
        })
    }

    fn enqueue_agent_turn_from<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
        notice: Option<&'a dure_app::AgentNoticeV1>,
    ) -> DomainStoreFuture<'a, AgentQueuedTurnRecordV1> {
        Box::pin(async move {
            Ok(self
                .enqueue_agent_turn_with_hold_reason(intent, origin, notice)
                .await?
                .receipt)
        })
    }

    fn enqueue_agent_turn_with_hold_reason<'a>(
        &'a self,
        intent: &'a AgentStartTurnIntentV1,
        origin: Option<AgentInputOriginV1>,
        notice: Option<&'a dure_app::AgentNoticeV1>,
    ) -> DomainStoreFuture<'a, AgentEnqueuedTurnV1> {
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
                let hold_reason = if receipt.state == AgentQueuedTurnStateV1::Queued {
                    let binding = required_binding(&mut tx, &intent.interaction_session_id).await?;
                    queue_hold_reason_on(&mut tx, &binding, &intent.client_message_id).await?
                } else {
                    None
                };
                tx.commit()
                    .await
                    .map_err(|error| map_sqlx("enqueue_agent_turn", error))?;
                return Ok(AgentEnqueuedTurnV1 {
                    receipt,
                    hold_reason,
                });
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
            let receipt = record_state_on(
                &mut tx,
                &binding,
                intent,
                AgentQueuedTurnStateV1::Queued,
                intent.requested_at_ms,
            )
            .await?;
            crate::agent_person_inputs::record_on(&mut tx, intent, origin).await?;
            if let Some(notice) = notice {
                crate::remote_message_notices::put_on(
                    &mut tx,
                    &intent.interaction_session_id,
                    &intent.client_message_id,
                    notice,
                )
                .await?;
            }
            let hold_reason =
                queue_hold_reason_on(&mut tx, &binding, &intent.client_message_id).await?;
            tx.commit()
                .await
                .map_err(|error| map_sqlx("enqueue_agent_turn", error))?;
            Ok(AgentEnqueuedTurnV1 {
                receipt,
                hold_reason,
            })
        })
    }

    fn cancel_queued_agent_turn<'a>(
        &'a self,
        request: &'a AgentCancelQueuedTurnV1,
        at_ms: i64,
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
            let binding = binding_on(&mut tx, &request.interaction_session_id)
                .await?
                .ok_or_else(|| DomainStoreErrorV1::NotFound {
                    entity: "agent_interaction",
                    id: request.interaction_session_id.to_string(),
                })?;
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
            sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(format!("SELECT DISTINCT session.agent_id FROM agent_queued_turns AS queued JOIN agent_interaction_sessions AS session USING (interaction_session_id) WHERE queued.state = 'queued' AND {eligible} ORDER BY session.agent_id")))
                .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                .fetch_all(&self.pool).await.map_err(|error| map_sqlx("read_queued_agents", error))?
                .into_iter().map(|id| AgentIdV1::new(id).map_err(|error| corrupt_identifier("queued agent", error))).collect()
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

    fn prepare_queued_agent_turn<'a>(
        &'a self,
        session: &'a AgentInteractionSessionIdV1,
        runtime: &'a AgentProviderRuntimeFenceV1,
        dispatched_at_ms: i64,
    ) -> DomainStoreFuture<'a, Option<AgentTurnEffectReceiptV1>> {
        Box::pin(async move {
            let mut tx = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("prepare_queued_turn", error))?;
            let binding = validate_current_runtime(&mut tx, session, runtime).await?;
            if queue_dispatch_blocker_on(&mut tx, &binding)
                .await?
                .is_some()
            {
                return Ok(None);
            }
            let source: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(next_input_sql()))
                .bind(session.as_str())
                .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|error| map_sqlx("claim_queued_turn", error))?;
            let Some(source) = source else {
                return Ok(None);
            };
            let mut queued = decode(&source)?.intent;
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
            record_state_on(
                &mut tx,
                &binding,
                &queued,
                AgentQueuedTurnStateV1::Dispatched,
                dispatched_at_ms,
            )
            .await?;
            let intent = AgentStartTurnIntentV1 {
                runtime: binding.runtime,
                requested_at_ms: dispatched_at_ms,
                ..queued
            };
            let prepared = match taken {
                Some(notice) => {
                    let body = AgentTimelineItemBodyV1::Notice {
                        notice,
                        markdown: intent.input.clone(),
                    };
                    record_turn_intent_with_body_on(&mut tx, &intent, body).await?
                }
                None => record_turn_intent_on(&mut tx, &intent).await?,
            };
            tx.commit()
                .await
                .map_err(|error| map_sqlx("prepare_queued_turn", error))?;
            Ok(Some(prepared))
        })
    }
}
