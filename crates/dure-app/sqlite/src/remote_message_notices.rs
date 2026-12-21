//! Who a message from an agent on another backend is from, while it waits in
//! a Chat's queue (#1799). A link queues the message as the agent's input,
//! framed in this backend's words, and records its sender here; a turn that
//! takes the input records it as Dure's notice, from this row, and the row
//! goes once the input leaves the queue, taken or withdrawn
//! ([`crate::agent_queue`]). Only clients read the sender: the agent's input
//! is the framed message.

use std::collections::BTreeMap;

use dure_app::{
    AgentClientMessageIdV1, AgentInteractionSessionIdV1, AgentNoticeSenderV1, AgentNoticeV1,
    AgentTimelineItemBodyV1, AgentTimelineRowV1, DomainStoreErrorV1,
};
use sqlx::{Row, SqliteConnection};

use crate::error::{corrupt_identifier, map_sqlx, serialization};

pub(crate) const REFUSED_WITH_FALLBACK: &str = "SELECT \
    EXISTS(SELECT 1 FROM agent_turn_effects \
      WHERE interaction_session_id = ?1 AND client_message_id = ?2 AND state = 'failed') \
    AND EXISTS(SELECT 1 FROM agent_queued_turns \
      WHERE interaction_session_id = ?1 AND client_message_id = ?2 || '-queued')";

/// Keep the failed attempt in the journal, but show its queued replacement
/// once. Preserve every cursor: a history page may end before the fallback's
/// own state row, and old clients already ignore unrecognized evidence.
pub(crate) async fn project_replaced_steers(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    mut rows: Vec<AgentTimelineRowV1>,
) -> Result<Vec<AgentTimelineRowV1>, DomainStoreErrorV1> {
    for row in &mut rows {
        if matches!(&row.item.body, AgentTimelineItemBodyV1::Notice { notice, .. }
            if matches!(notice.kind, dure_app::AgentNoticeKindV1::RemoteMessage | dure_app::AgentNoticeKindV1::ChildResults))
            && let Some(id) = &row.item.client_message_id
            && sqlx::query_scalar::<_, bool>(REFUSED_WITH_FALLBACK)
                .bind(session.as_str())
                .bind(id.as_str())
                .fetch_one(&mut *connection)
                .await
                .map_err(|error| map_sqlx("read_remote_message_fallback", error))?
        {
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

/// One row per queued input a link gave a Chat, which goes when the input
/// leaves the queue.
pub(crate) const CREATE_ALL: [&str; 1] = [r#"
CREATE TABLE IF NOT EXISTS remote_message_notices (
    interaction_session_id TEXT NOT NULL
        REFERENCES agent_interaction_sessions(interaction_session_id) ON DELETE CASCADE,
    client_message_id TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (interaction_session_id, client_message_id)
)
"#];

/// Records who the queued input `input` is from.
pub(crate) async fn put_on(
    connection: &mut SqliteConnection,
    session: &AgentInteractionSessionIdV1,
    input: &AgentClientMessageIdV1,
    from: &AgentNoticeSenderV1,
) -> Result<(), DomainStoreErrorV1> {
    from.validate()?;
    let record = serde_json::to_string(from)
        .map_err(|error| serialization("remote message notice", error))?;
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

fn notice(source: &str) -> Result<AgentNoticeV1, DomainStoreErrorV1> {
    let from: AgentNoticeSenderV1 = serde_json::from_str(source)
        .map_err(|error| serialization("remote message notice", error))?;
    Ok(AgentNoticeV1::remote_message(from))
}
