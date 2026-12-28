//! Whether an input a turn took may be given back. A direct input need never
//! have waited in the queue. Its effect owns this fact even across a restart.
//! Neither the input nor its provider's answer changes on withdrawal.
use super::*;

pub(crate) async fn withdrawn_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    id: &str,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM agent_turn_effects \
         WHERE interaction_session_id = ?1 AND withdrawn \
           AND (client_message_id = ?2 OR (client_message_id = ?3 AND cut_notice_id IS NULL)))",
    )
    .bind(session.as_str())
    .bind(id)
    .bind(dure_app::refused_steer_original_id(id))
    .fetch_one(connection)
    .await
    .map_err(|error| map_sqlx("read_agent_input_withdrawal", error))
}

impl SqliteDomainStore {
    /// Whether the provider acknowledged this input. None for a withdrawn
    /// input, which the notice omits. The write checks each source again.
    pub async fn cut_input_acknowledged(
        &self,
        session: &AgentInteractionSessionIdV1,
        id: &AgentClientMessageIdV1,
    ) -> Result<Option<bool>, DomainStoreErrorV1> {
        sqlx::query_scalar(
            "SELECT CASE WHEN NOT withdrawn THEN state = 'accepted' END \
             FROM agent_turn_effects WHERE interaction_session_id = ?1 AND client_message_id = ?2",
        )
        .bind(session.as_str())
        .bind(id.as_str())
        .fetch_optional(&self.pool)
        .await
        .map(|row| row.unwrap_or(Some(false)))
        .map_err(|error| map_sqlx("read_agent_input_withdrawal", error))
    }

    /// Stop future returns of this input and its edits. Return the IDs of
    /// shared notices already handled here, even on a repeated withdrawal.
    pub async fn withdraw_input_returns(
        &self,
        session: &AgentInteractionSessionIdV1,
        original: &AgentClientMessageIdV1,
        at_ms: i64,
    ) -> Result<BTreeSet<String>, DomainStoreErrorV1> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(store_error)?;
        let notices = sqlx::query_scalar::<_, Option<String>>(
            "UPDATE agent_turn_effects SET withdrawn = 1 \
             WHERE interaction_session_id = ?1 AND (client_message_id = ?2 OR (client_message_id GLOB ?3 AND client_message_id NOT GLOB '*-queued')) \
             RETURNING cut_notice_id",
        )
        .bind(session.as_str())
        .bind(original.as_str())
        .bind(format!("{}*", dure_app::edited_input_prefix(original.as_str())))
        .fetch_all(&mut *tx)
        .await
        .map_err(store_error)?
        .into_iter()
        .flatten()
        .collect::<BTreeSet<_>>();
        for notice in &notices {
            let id = AgentClientMessageIdV1::new(notice)
                .map_err(|error| corrupt_identifier("cut notice", error))?;
            refresh_on(&mut tx, session, &id, at_ms).await?;
        }
        tx.commit().await.map_err(store_error)?;
        Ok(notices)
    }
}

fn store_error(error: sqlx::Error) -> DomainStoreErrorV1 {
    map_sqlx("cancel_queued_turn", error)
}

/// A withdrawal may have committed since the tail was read. Link only
/// the remaining inputs and use the first one's second ID, so withdrawing
/// the original opener cannot cancel a different person's message.
pub(super) async fn link_on(
    connection: &mut SqliteConnection,
    intent: &AgentStartTurnIntentV1,
    sources: &[(AgentClientMessageIdV1, String)],
) -> Result<AgentStartTurnIntentV1, DomainStoreErrorV1> {
    let mut kept = Vec::new();
    let mut notice = intent.clone();
    for (source, words) in sources {
        let id = if kept.is_empty() {
            dure_app::refused_steer_queue_id(source.as_str())
        } else {
            notice.client_message_id.to_string()
        };
        let linked = sqlx::query(
            "UPDATE agent_turn_effects SET cut_notice_id = ?3 \
             WHERE interaction_session_id = ?1 AND client_message_id = ?2 \
               AND state = 'accepted' AND NOT withdrawn AND cut_notice_id IS NULL",
        )
        .bind(intent.interaction_session_id.as_str())
        .bind(source.as_str())
        .bind(&id)
        .execute(&mut *connection)
        .await
        .map_err(store_error)?;
        if linked.rows_affected() == 0 {
            continue;
        }
        if kept.is_empty() {
            notice.turn_id = dure_app::AgentTurnIdV1::new(&id)
                .map_err(|error| corrupt_identifier("cut turn", error))?;
            notice.client_message_id = AgentClientMessageIdV1::new(id)
                .map_err(|error| corrupt_identifier("cut notice", error))?;
        }
        kept.push(words);
    }
    if kept.is_empty() {
        // queue_input treats an already settled key as a no-op.
        return Err(DomainStoreErrorV1::IdempotencyConflict {
            reason: "all cut inputs were withdrawn or already returned".into(),
        });
    }
    notice.input = dure_app::cut_notice_with_messages(&kept);
    notice.validate()?;
    Ok(notice)
}

/// The notice won the race. Keep its identity and place, rebuilding from
/// the original inputs so even words identical to a separator stay intact.
pub(crate) async fn refresh_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    id: &AgentClientMessageIdV1,
    at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let Some(mut notice) = receipt_on(connection, session, id).await? else {
        return Ok(());
    };
    if notice.state != AgentQueuedTurnStateV1::Queued
        || turn_effect_on(connection, session, id).await?.is_some()
    {
        return Ok(());
    }
    let words: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT CASE WHEN NOT withdrawn THEN json_extract(intent_json, '$.input') END FROM agent_turn_effects \
         WHERE interaction_session_id = ?1 AND cut_notice_id = ?2 \
         ORDER BY timeline_sequence",
    )
    .bind(session.as_str())
    .bind(id.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(store_error)?;
    if words.is_empty() {
        // A released fallback that never held a cut notice.
        return Ok(());
    }
    let words: Vec<_> = words.into_iter().flatten().collect();
    if words.is_empty() {
        let binding = required_binding(connection, session).await?;
        record_state_on(
            connection,
            &binding,
            &notice.intent,
            AgentQueuedTurnStateV1::Canceled,
            at_ms,
        )
        .await?;
    } else {
        notice.intent.input = dure_app::cut_notice_with_messages(&words);
        sqlx::query(
            "UPDATE agent_queued_turns SET record_json = ?3 \
             WHERE interaction_session_id = ?1 AND client_message_id = ?2",
        )
        .bind(session.as_str())
        .bind(id.as_str())
        .bind(encode(&notice)?)
        .execute(connection)
        .await
        .map_err(store_error)?;
    }
    Ok(())
}
