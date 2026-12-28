//! Dure's notice a queued input is, while it waits in a Chat's queue: who a
//! message from an agent on another backend is from (#1799), or the move to
//! another account a switch's continuation is (#2790). A turn that takes the
//! input records it as Dure's notice, from this row, and the row goes once
//! the input leaves the queue, taken or withdrawn ([`crate::agent_queue`]).
//! Only clients read the notice: the agent's input is the queued text.
//!
//! A remote message's row is its sender, as an older backend reads it; a
//! row of any later kind is the whole notice, with its summary. A notice of
//! a kind this version doesn't know reads as one by its summary, and is
//! never written back.

use std::collections::BTreeMap;

use dure_app::{
    AgentClientMessageIdV1, AgentInteractionSessionIdV1, AgentNoticeKindV1, AgentNoticeSenderV1,
    AgentNoticeV1, AgentTimelineItemBodyV1, AgentTimelineRowV1, DomainStoreErrorV1,
};
use sqlx::{Row, SqliteConnection};

use crate::error::{corrupt_identifier, map_sqlx, serialization};

pub(crate) fn unconfirmed_fallback_sql() -> String {
    let confirmed = crate::agent_queue::not_unconfirmed_fallback_sql(3);
    format!(
        "SELECT EXISTS(SELECT 1 FROM agent_queued_turns AS queued \
        WHERE queued.interaction_session_id = ?1 AND queued.client_message_id = ?2 \
          AND NOT ({confirmed}))"
    )
}

pub(crate) const REFUSED_WITH_FALLBACK: &str = "SELECT \
    EXISTS(SELECT 1 FROM agent_turn_effects \
      WHERE interaction_session_id = ?1 AND client_message_id = ?2 AND state = 'failed' \
        AND COALESCE(json_extract(provider_receipt_json, '$.errorCode'), '') <> ?3) \
    AND EXISTS(SELECT 1 FROM agent_queued_turns \
      WHERE interaction_session_id = ?1 AND client_message_id = ?2 || '-queued')";

/// Whether the original input's effect is now accepted, so its unconfirmed
/// error row no longer applies (#4301).
pub(crate) const CONFIRMED_INPUT: &str = "SELECT EXISTS(\
    SELECT 1 FROM agent_turn_effects \
    WHERE interaction_session_id = ?1 AND client_message_id = ?2 AND state = 'accepted')";

pub(crate) async fn confirmed_input_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    id: &AgentClientMessageIdV1,
) -> Result<bool, DomainStoreErrorV1> {
    sqlx::query_scalar(CONFIRMED_INPUT)
        .bind(session.as_str())
        .bind(id.as_str())
        .fetch_one(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_confirmed_input", error))
}

/// Whether a `<id>-queued` timeline row belongs to a fallback copy that was
/// taken back after the provider's event stream confirmed the original input
/// (#4301), including if that turn was later cut and requeued anew.
pub(crate) const CONFIRMED_FALLBACK: &str = "SELECT EXISTS(\
    SELECT 1 FROM agent_turn_effects AS effect \
    WHERE effect.interaction_session_id = ?1 \
      AND effect.client_message_id = ?2 \
      AND effect.state = 'accepted' \
      AND (NOT EXISTS(\
          SELECT 1 FROM agent_queued_turns AS queued \
          WHERE queued.interaction_session_id = ?1 \
            AND queued.client_message_id = ?3) \
        OR EXISTS(\
          SELECT 1 FROM agent_timeline_rows AS cut \
          WHERE cut.interaction_session_id = ?1 \
            AND cut.timeline_epoch = ?4 \
            AND cut.sequence > ?5 \
            AND cut.turn_id = effect.turn_id \
            AND cut.body_type = 'lifecycle' \
            AND cut.lifecycle_state = 'turn_failed' \
            AND json_extract(cut.body_json, '$.detail') = 'runtime_replaced')))";

// Keep the page range on the outside of the join, with one effect key per row.
pub(crate) const CLOUD_REFUSALS: &str = "SELECT r.client_message_id FROM agent_timeline_rows r \
             CROSS JOIN agent_turn_effects e USING (interaction_session_id, client_message_id) \
             WHERE r.interaction_session_id = ?1 AND r.timeline_epoch = ?2 AND r.sequence BETWEEN ?3 AND ?4 \
               AND e.state = 'failed' AND json_extract(e.provider_receipt_json, '$.errorCode') = 'cloud_thread_busy'";

/// Keep the failed attempt in the journal, but show its queued replacement
/// once. Preserve every cursor: a history page may end before the fallback's
/// own state row, and old clients already ignore unrecognized evidence.
pub(crate) async fn project_replaced_steers(
    connection: &mut SqliteConnection,
    binding: &dure_app::AgentInteractionBindingV1,
    mut rows: Vec<AgentTimelineRowV1>,
) -> Result<Vec<AgentTimelineRowV1>, DomainStoreErrorV1> {
    let session = &binding.interaction_session_id;
    // A provisional cloud start is visible until refusal. Preserve its
    // cursors but show just the replacement, as for a refused steer.
    let mut busy = std::collections::BTreeSet::new();
    if binding.provider_id.as_str() == "codex"
        && let (Some(first), Some(last)) = (rows.first(), rows.last())
    {
        let ids = sqlx::query_scalar::<_, String>(CLOUD_REFUSALS)
            .bind(session.as_str())
            .bind(binding.timeline_epoch.as_str())
            .bind(first.cursor.sequence)
            .bind(last.cursor.sequence)
            .fetch_all(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_cloud_refusals", error))?;
        busy.extend(ids);
    }
    for row in &mut rows {
        // Released clients also deduplicate notices against queue state rows.
        // Preserve the cursor, but do not let an old erroneous copy hide the
        // original unconfirmed notice or appear as input still waiting to send.
        if matches!(&row.item.body, AgentTimelineItemBodyV1::QueuedInput { .. })
            && let Some(id) = &row.item.client_message_id
            && let Some(original) = dure_app::refused_steer_original_id(id.as_str())
        {
            if sqlx::query_scalar::<_, bool>(sqlx::AssertSqlSafe(unconfirmed_fallback_sql()))
                .bind(session.as_str())
                .bind(id.as_str())
                .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                .fetch_one(&mut *connection)
                .await
                .map_err(|error| map_sqlx("read_unconfirmed_fallback", error))?
            {
                row.item.body = AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "dure.delivery".into(),
                    kind: "unconfirmed".into(),
                    value: serde_json::json!({"queuedClientMessageId": id.as_str()}),
                };
                continue;
            }
            if sqlx::query_scalar::<_, bool>(CONFIRMED_FALLBACK)
                .bind(session.as_str())
                .bind(original)
                .bind(id.as_str())
                .bind(binding.timeline_epoch.as_str())
                .bind(row.cursor.sequence)
                .fetch_one(&mut *connection)
                .await
                .map_err(|error| map_sqlx("read_confirmed_fallback", error))?
            {
                row.item.body = AgentTimelineItemBodyV1::ProviderEvidence {
                    namespace: "dure.delivery".into(),
                    kind: "confirmed".into(),
                    value: serde_json::json!({"queuedClientMessageId": id.as_str()}),
                };
                continue;
            }
        }
        // Both rows of a start nobody answered go, the one that says so and
        // the one that closed its turn (#4817).
        let confirmed = match (&row.item.body, &row.item.client_message_id) {
            (AgentTimelineItemBodyV1::Error { code, .. }, Some(id))
                if code == dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE =>
            {
                confirmed_input_on(connection, session, id).await?
            }
            (
                AgentTimelineItemBodyV1::Lifecycle {
                    state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
                    ..
                },
                Some(_),
            ) => crate::agent_timeline::went_on_after_on(connection, binding, row).await?,
            _ => false,
        };
        if confirmed && let Some(id) = &row.item.client_message_id {
            row.item.body = AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "dure.delivery".into(),
                kind: "confirmed".into(),
                value: serde_json::json!({"clientMessageId": id.as_str()}),
            };
            continue;
        }
        let Some(id) = &row.item.client_message_id else {
            continue;
        };
        let replaced = match &row.item.body {
            AgentTimelineItemBodyV1::Lifecycle {
                state:
                    dure_app::AgentTimelineLifecycleStateV1::TurnStarted
                    | dure_app::AgentTimelineLifecycleStateV1::TurnCanceled,
                ..
            }
            | AgentTimelineItemBodyV1::Message {
                role: dure_app::AgentTimelineMessageRoleV1::User,
                ..
            } => busy.contains(id.as_str()),
            AgentTimelineItemBodyV1::Notice { notice, .. } if notice.kind.given_again() => {
                sqlx::query_scalar::<_, bool>(REFUSED_WITH_FALLBACK)
                    .bind(session.as_str())
                    .bind(id.as_str())
                    .bind(dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE)
                    .fetch_one(&mut *connection)
                    .await
                    .map_err(|error| map_sqlx("read_remote_message_fallback", error))?
            }
            _ => false,
        };
        if replaced {
            row.item.body = AgentTimelineItemBodyV1::ProviderEvidence {
                namespace: "dure.delivery".into(),
                kind: "refused_steer".into(),
                value: serde_json::json!({
                    "queuedClientMessageId": dure_app::refused_steer_queue_id(id.as_str())
                }),
            };
        }
    }
    Ok(rows)
}

/// One row per queued input that is Dure's notice, which goes when the
/// input leaves the queue.
pub(crate) const CREATE_ALL: [&str; 1] = [r#"
CREATE TABLE IF NOT EXISTS remote_message_notices (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (interaction_session_id, client_message_id)
)
"#];

/// Records the notice the queued input `input` is.
pub(crate) async fn put_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
    notice: &AgentNoticeV1,
) -> Result<(), DomainStoreErrorV1> {
    notice.validate_written()?;
    let record = match (notice.kind, &notice.sender) {
        (AgentNoticeKindV1::RemoteMessage, Some(sender)) => serde_json::to_string(sender),
        _ => serde_json::to_string(notice),
    }
    .map_err(|error| serialization("waiting notice", error))?;
    sqlx::query(
        "INSERT INTO remote_message_notices (interaction_session_id, client_message_id, \
         record_json) VALUES (?1, ?2, ?3) ON CONFLICT(interaction_session_id, \
         client_message_id) DO UPDATE SET record_json = excluded.record_json",
    )
    .bind(session.as_str())
    .bind(input.as_str())
    .bind(record)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("write_remote_message_notice", error))?;
    Ok(())
}

/// Dure's notice the queued input `input` is, when a link gave it.
pub(crate) async fn notice_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
) -> Result<Option<AgentNoticeV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM remote_message_notices WHERE interaction_session_id = ?1 \
         AND client_message_id = ?2",
    )
    .bind(session.as_str())
    .bind(input.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_remote_message_notice", error))?
    .map(|source| notice(&source))
    .transpose()
}

/// Dure's notices that wait in the conversation's queue, by input.
pub(crate) async fn waiting_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
) -> Result<BTreeMap<AgentClientMessageIdV1, AgentNoticeV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(
        "SELECT client_message_id, record_json FROM remote_message_notices \
         WHERE interaction_session_id = ?1",
    )
    .bind(session.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_remote_message_notices", error))?;
    rows.into_iter()
        .map(|row| {
            let input: String = row
                .try_get("client_message_id")
                .map_err(|error| map_sqlx("read_remote_message_notices", error))?;
            let source: String = row
                .try_get("record_json")
                .map_err(|error| map_sqlx("read_remote_message_notices", error))?;
            let input = AgentClientMessageIdV1::new(input)
                .map_err(|error| corrupt_identifier("remote message input", error))?;
            Ok((input, notice(&source)?))
        })
        .collect()
}

/// Forgets who `input` is from: it left the queue, and a notice a turn took
/// is in the timeline.
pub(crate) async fn drop_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM remote_message_notices WHERE interaction_session_id = ?1 \
         AND client_message_id = ?2",
    )
    .bind(session.as_str())
    .bind(input.as_str())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("drop_remote_message_notice", error))?;
    Ok(())
}

/// The notice a row holds, as [`put_on`] writes it or as a sender.
pub(crate) fn notice(source: &str) -> Result<AgentNoticeV1, DomainStoreErrorV1> {
    let record: serde_json::Value =
        serde_json::from_str(source).map_err(|error| serialization("waiting notice", error))?;
    if record.get("kind").is_some() {
        return serde_json::from_value(record)
            .map_err(|error| serialization("waiting notice", error));
    }
    let from: AgentNoticeSenderV1 =
        serde_json::from_value(record).map_err(|error| serialization("waiting notice", error))?;
    Ok(AgentNoticeV1::remote_message(from))
}
